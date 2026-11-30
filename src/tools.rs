//! yt-dlp, ffmpeg and Deno (which yt-dlp needs for YouTube) on Windows,
//! fetched by the installer (`--fetch-tools-into`) into a `tools` folder
//! beside transclip.exe, which Transclip puts first on PATH. On a Mac,
//! Homebrew installs them.
//!
//! Every download is checked against a fingerprint before it's used.
//! ffmpeg's and Deno's are fixed here, for fixed versions. yt-dlp has to be
//! its latest, as YouTube changes often, so it's checked against the list of
//! fingerprints yt-dlp publishes with that release.

use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};

use crate::progress::{MUTED, RESET};
use crate::show::Show;

const YT_DLP: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";

/// Gyan's "essentials" build, the one ffmpeg.org points Windows users to.
const FFMPEG_ZIP: &str =
    "https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-essentials_build.zip";
const FFMPEG_SHA256: &str = "b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd";
const FFMPEG_BIN: &str = "ffmpeg-9.1-essentials_build/bin";

const DENO_ZIP: &str =
    "https://github.com/denoland/deno/releases/download/v2.9.8/deno-x86_64-pc-windows-msvc.zip";
const DENO_SHA256: &str = "cba84b26e0df5ae7f74fc66b86a95b866872a86292ebd84fa1e959927edd93bf";

/// What unfinished files and folders in `tools` are called, so the uninstaller
/// can clear up any left behind without touching anyone else's: its rules
/// (packaging/windows/transclip.iss) have to match these.
const PART_PREFIX: &str = ".transclip-";
const PART_SUFFIX: &str = ".part";
const UNZIP_PREFIX: &str = ".transclip-unzip-";

/// Fetch the tools into `dir`. yt-dlp is always fetched afresh (YouTube
/// changes often, and running the installer again should bring the latest);
/// ffmpeg and Deno only if missing, so running it again after a failure
/// doesn't fetch them twice.
pub fn fetch_into(dir: &Path) -> Result<()> {
    if !cfg!(windows) {
        bail!("--fetch-tools-into is for the Windows installer; on a Mac, Homebrew installs these");
    }
    std::fs::create_dir_all(dir)?;
    let show = Show::lines();
    eprintln!("{MUTED}•{RESET} Downloading yt-dlp");
    let sums = text_from(&format!("{YT_DLP}/SHA2-256SUMS"))?;
    let sha = sha256_for(&sums, "yt-dlp.exe")
        .ok_or_else(|| anyhow!("yt-dlp's list of fingerprints has no yt-dlp.exe"))?;
    let part = download(
        &format!("{YT_DLP}/yt-dlp.exe"),
        "yt-dlp.exe",
        &sha,
        dir,
        &show,
    )?;
    // On failure the error is the io::Error alone, so the staging file is
    // dropped (and deleted) here, not carried out of a run that then exits.
    part.persist(dir.join("yt-dlp.exe"))
        .map_err(|e| anyhow!(e.error).context("couldn't put yt-dlp.exe in place"))?;
    if !(dir.join("ffmpeg.exe").is_file() && dir.join("ffprobe.exe").is_file()) {
        eprintln!("{MUTED}•{RESET} Downloading ffmpeg");
        let zip = download(FFMPEG_ZIP, "ffmpeg.zip", FFMPEG_SHA256, dir, &show)?;
        unzip(
            &zip,
            dir,
            &[
                (&format!("{FFMPEG_BIN}/ffmpeg.exe"), "ffmpeg.exe"),
                (&format!("{FFMPEG_BIN}/ffprobe.exe"), "ffprobe.exe"),
            ],
        )?;
    }
    if !dir.join("deno.exe").is_file() {
        eprintln!("{MUTED}•{RESET} Downloading Deno");
        let zip = download(DENO_ZIP, "deno.zip", DENO_SHA256, dir, &show)?;
        unzip(&zip, dir, &[("deno.exe", "deno.exe")])?;
    }
    eprintln!("{MUTED}•{RESET} yt-dlp, ffmpeg and Deno ready");
    Ok(())
}

/// A small text file, such as a list of fingerprints.
fn text_from(url: &str) -> Result<String> {
    let out = crate::program::command("curl")
        .context("couldn't find curl")?
        .args([
            "-sSL",
            "--fail",
            "--connect-timeout",
            "30",
            "--max-time",
            "120",
        ])
        .arg(url)
        .output()
        .context("couldn't run curl")?;
    if !out.status.success() {
        bail!(
            "Couldn't download {url} ({})",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The fingerprint for `file` in a SHA256SUMS-style list ("<hash>  <file>").
fn sha256_for(sums: &str, file: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        (name == file && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()))
            .then(|| hash.to_ascii_lowercase())
    })
}

/// Download `url` into a staging file in `dir`, checked against `sha256`.
/// The staging file is deleted on any error, or if the run is cut short.
fn download(
    url: &str,
    name: &str,
    sha256: &str,
    dir: &Path,
    show: &Show,
) -> Result<tempfile::TempPath> {
    crate::cleanup::wait_if_stopping();
    let part = tempfile::Builder::new()
        .prefix(&format!("{PART_PREFIX}{name}."))
        .suffix(PART_SUFFIX)
        .tempfile_in(dir)?
        .into_temp_path();
    crate::cleanup::register(&part);
    let got = crate::transcribe::download_checked(url, name, &part, sha256, show, 0);
    // If it was stopped, leave the file to that, which tries again if Windows
    // won't delete it at first.
    crate::cleanup::wait_if_stopping();
    crate::cleanup::unregister(&part);
    got?;
    Ok(part)
}

/// Take `files` (path in the zip, name to give it) out of `zip` into `dir`,
/// with Windows' own tar. The zip itself is deleted afterwards, and stays
/// registered for deleting until then, in case the run is cut short.
fn unzip(zip: &Path, dir: &Path, files: &[(&str, &str)]) -> Result<()> {
    crate::cleanup::register(zip);
    let unzipped = unzip_registered(zip, dir, files);
    crate::cleanup::unregister(zip);
    unzipped
}

fn unzip_registered(zip: &Path, dir: &Path, files: &[(&str, &str)]) -> Result<()> {
    let out = tempfile::Builder::new()
        .prefix(UNZIP_PREFIX)
        .tempdir_in(dir)?;
    crate::cleanup::register(out.path());
    let mut tar = crate::program::command("tar").context("couldn't find Windows' tar")?;
    // From inside `dir`, with plain names only: Windows' tar reads its
    // arguments in the PC's own code page, and `dir` can be in any script.
    let name = |p: &Path| p.file_name().map(std::ffi::OsStr::to_os_string);
    let (Some(zip_name), Some(out_name)) = (name(zip), name(out.path())) else {
        bail!("Couldn't unpack {}", zip.display());
    };
    tar.current_dir(dir)
        .arg("-xf")
        .arg(zip_name)
        .arg("-C")
        .arg(out_name);
    tar.args(files.iter().map(|(inside, _)| *inside));
    let status = tar.status().context("couldn't run tar");
    let moved = status.and_then(|s| {
        if !s.success() {
            bail!("Couldn't unpack {}", zip.display());
        }
        for (inside, name) in files {
            std::fs::rename(out.path().join(inside), dir.join(name))
                .with_context(|| format!("couldn't put {name} in place"))?;
        }
        Ok(())
    });
    crate::cleanup::unregister(out.path());
    moved
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows' tar reads its arguments in the PC's own code page, so a path
    /// in another script (a user's name, say) was lost on the way to it.
    #[cfg(any(windows, target_os = "macos"))] // bsdtar, which does zips
    #[test]
    fn unpacks_in_a_folder_named_in_any_script() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("Önï 日本語").join("tools");
        std::fs::create_dir_all(dir.join("pkg/bin")).unwrap();
        std::fs::write(dir.join("pkg/bin/tool.exe"), b"program").unwrap();
        let made = crate::program::command("tar")
            .unwrap()
            .current_dir(&dir)
            .args(["-a", "-cf", "t.zip", "pkg"])
            .status()
            .unwrap();
        assert!(made.success());
        std::fs::remove_dir_all(dir.join("pkg")).unwrap();
        unzip(
            &dir.join("t.zip"),
            &dir,
            &[("pkg/bin/tool.exe", "tool.exe")],
        )
        .unwrap();
        assert_eq!(std::fs::read(dir.join("tool.exe")).unwrap(), b"program");
        // Only the zip and the program: the unpacking folder is gone.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    }

    /// The uninstaller clears up by these names, and only these.
    #[test]
    fn the_uninstaller_knows_the_unfinished_files_by_name() {
        let iss = include_str!("../packaging/windows/transclip.iss");
        let wild: Vec<&str> = iss
            .lines()
            .filter(|l| l.starts_with("Type:") && l.contains('*'))
            .collect();
        assert_eq!(
            wild,
            [
                format!(r#"Type: files; Name: "{{app}}\tools\{PART_PREFIX}*{PART_SUFFIX}""#),
                format!(r#"Type: filesandordirs; Name: "{{app}}\tools\{UNZIP_PREFIX}*""#),
            ]
        );
    }

    #[test]
    fn reads_a_fingerprint_list() {
        let sums = "\
0d5b0f7c1d0ba7e3cd5b9c3a4f6a3d0b0e6d0a7b1e0c5a9d8f7e6d5c4b3a2918  yt-dlp
f5389d3698ecde4ef06f4e6b1ce0294fe9ac1396228c8990b8d3416d6d177a7d  yt-dlp.exe
F5389D3698ECDE4EF06F4E6B1CE0294FE9AC1396228C8990B8D3416D6D177A7E *yt-dlp_x86.exe
";
        assert_eq!(
            sha256_for(sums, "yt-dlp.exe").as_deref(),
            Some("f5389d3698ecde4ef06f4e6b1ce0294fe9ac1396228c8990b8d3416d6d177a7d")
        );
        assert_eq!(
            sha256_for(sums, "yt-dlp_x86.exe").as_deref(),
            Some("f5389d3698ecde4ef06f4e6b1ce0294fe9ac1396228c8990b8d3416d6d177a7e")
        );
        assert_eq!(sha256_for(sums, "missing.exe"), None);
        assert_eq!(sha256_for("not-a-hash  yt-dlp.exe", "yt-dlp.exe"), None);
    }
}
