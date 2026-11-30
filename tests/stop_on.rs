//! The Windows installer's Skip download button, run for real: it sets an
//! event, and Transclip stops and deletes what's half-downloaded.
#![cfg(windows)]

use std::io::Read;
use std::net::TcpListener;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Threading::{CreateEventW, ResetEvent, SetEvent};

#[test]
fn skipping_a_download_stops_it_and_leaves_nothing() {
    // A proxy that never answers, so the download hangs (and nothing is
    // fetched from the internet).
    let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    proxy.set_nonblocking(true).unwrap();
    let address = format!("http://{}", proxy.local_addr().unwrap());
    let name = format!("Local\\transclip-test-{}", std::process::id());
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: the name ends in a 0, and outlives the call.
    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, wide.as_ptr()) };
    assert!(!event.is_null());

    // The model has a partial file by the time curl starts; the tools begin
    // with a list that goes to memory. The last time the event is set before
    // Transclip starts.
    for (fetch, early) in [
        ("--fetch-model-into", false),
        ("--fetch-tools-into", false),
        ("--fetch-model-into", true),
    ] {
        if early {
            // SAFETY: the event made above.
            unsafe { SetEvent(event) };
        }
        let dir = tempfile::tempdir().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let run = Command::new(env!("CARGO_BIN_EXE_transclip"))
            .arg(fetch)
            .arg(dir.path())
            .args(["--stop-on", &name])
            .env("HTTPS_PROXY", &address)
            .env_remove("ALL_PROXY")
            .env_remove("NO_PROXY")
            .env("TEMP", temp.path())
            .env("TMP", temp.path())
            .spawn()
            .unwrap();
        let mut run = Started(run);
        let start = Instant::now();
        // Until curl has started, and is waiting for the proxy. (Stopped
        // early, it may never start.)
        let curl = loop {
            match proxy.accept() {
                Ok((curl, _)) => break Some(curl),
                Err(_) if early && run.0.try_wait().unwrap().is_some() => break None,
                Err(_) if start.elapsed() > Duration::from_secs(20) => {
                    panic!("{fetch}: curl didn't reach the proxy");
                }
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        };
        if !early {
            if fetch == "--fetch-model-into" {
                assert!(files_in(dir.path()).iter().any(|f| f.ends_with(".part")));
            }
            // SAFETY: the event made above.
            unsafe { SetEvent(event) };
        }
        let code = loop {
            if let Some(status) = run.0.try_wait().unwrap() {
                break status.code();
            }
            if start.elapsed() > Duration::from_secs(40) {
                panic!("{fetch} didn't stop");
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        assert_eq!(code, Some(130), "{fetch}");
        // curl has gone too: its connection ends.
        if let Some(mut curl) = curl {
            curl.set_nonblocking(false).unwrap();
            curl.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut asked = Vec::new();
            if let Err(e) = curl.read_to_end(&mut asked) {
                assert_eq!(e.kind(), std::io::ErrorKind::ConnectionReset, "{fetch}");
            }
        }
        assert_eq!(files_in(dir.path()), [""; 0], "{fetch}");
        assert_eq!(files_in(temp.path()), [""; 0], "{fetch}");
        assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 0);
        // SAFETY: the event made above.
        unsafe { ResetEvent(event) };
    }
}

/// Ended if the test fails, and what it started with it: it's in a job, which
/// ends when it does.
struct Started(Child);

impl Drop for Started {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Every file in `dir` and the folders in it.
fn files_in(dir: &std::path::Path) -> Vec<String> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        if entry.path().is_dir() {
            files.extend(files_in(&entry.path()));
        } else {
            files.push(entry.path().display().to_string());
        }
    }
    files
}
