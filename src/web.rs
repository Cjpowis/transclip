//! Asking the internet for something: Apple's lookup, a podcast's feed and
//! what's listed in it. These addresses are written by anyone, so each is
//! checked first, and so is where it leads. HTTPS alone isn't enough: a device
//! at home can have a certificate too, and a connection is made before one is
//! looked at.
//!
//! What yt-dlp downloads doesn't come through here.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

/// The longest address there may be.
const LONGEST: usize = 4096;

/// How often an address may send us on to another.
const REDIRECTS: usize = 5;

/// How long one request may take, connecting and all.
const ONE_REQUEST: Duration = Duration::from_secs(10);

/// How long a name may take to be looked up.
const ONE_NAME: Duration = Duration::from_secs(5);

/// An https address taken apart, to be put together again for curl, so that
/// what was checked is what's asked for.
#[derive(Clone, Debug)]
pub struct Address {
    /// In lower case.
    pub site: String,
    /// From the first "/" or "?", without any "#".
    pub rest: String,
}

/// By what's asked for: "https://good.com" is "https://good.com/".
impl PartialEq for Address {
    fn eq(&self, other: &Address) -> bool {
        self.url() == other.url()
    }
}

impl Eq for Address {}

impl Address {
    /// None unless it's a plain address on a public site: https, with no
    /// name, password or port, and a site that isn't numbers or a name only
    /// a home network knows. One written "http://" is asked for securely.
    pub fn read(written: &str) -> Option<Address> {
        let odd = |b: u8| b <= b' ' || b == 0x7f || b == b'\\' || b == b'"';
        if written.len() > LONGEST || written.bytes().any(odd) {
            return None;
        }
        let after = |scheme: &str| {
            let start = written.get(..scheme.len())?;
            start
                .eq_ignore_ascii_case(scheme)
                .then(|| &written[scheme.len()..])
        };
        let (address, port) = match (after("https://"), after("http://")) {
            (Some(address), _) => (address, ":443"),
            (None, Some(address)) => (address, ":80"),
            (None, None) => return None,
        };
        let address = address.split('#').next().unwrap_or_default();
        let end = address.find(['/', '?']).unwrap_or(address.len());
        let (site, rest) = address.split_at(end);
        // Any "@" or other ":" is refused with whatever else isn't a name.
        let site = site.strip_suffix(port).unwrap_or(site).to_ascii_lowercase();
        is_public_name(&site).then(|| Address {
            site,
            rest: rest.to_string(),
        })
    }

    pub fn url(&self) -> String {
        let slash = if self.rest.starts_with('/') { "" } else { "/" };
        format!("https://{}{slash}{}", self.site, self.rest)
    }

    /// An address found at this one: where it sends us on to, or one in a list
    /// there, which can be written from here.
    pub fn join(&self, next: &str) -> Option<Address> {
        let path = self.rest.split('?').next().unwrap_or_default();
        let folder = path.rfind('/').map_or("/", |at| &path[..=at]);
        let scheme = next
            .split(['/', '?', '#'])
            .next()
            .is_some_and(|start| start.contains(':'));
        if scheme {
            Address::read(next)
        } else if next.starts_with("//") {
            Address::read(&format!("https:{next}"))
        } else if next.starts_with('/') {
            Address::read(&format!("https://{}{next}", self.site))
        } else {
            Address::read(&format!("https://{}{folder}{next}", self.site))
        }
    }
}

/// Whether a site's name is one anyone could look up. No number is, however
/// it's written.
fn is_public_name(site: &str) -> bool {
    const AT_HOME: [&str; 11] = [
        "local",
        "localhost",
        "internal",
        "lan",
        "home",
        "corp",
        "test",
        "invalid",
        "example",
        "onion",
        "localdomain",
    ];
    let labels: Vec<&str> = site.split('.').collect();
    let plain = |label: &&str| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    let last = labels.last().copied().unwrap_or_default();
    site.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(plain)
        && last.bytes().any(|b| b.is_ascii_alphabetic())
        && !last.starts_with("0x")
        && !AT_HOME.contains(&last)
        && !site.ends_with(".home.arpa")
}

/// Whether an address is one on the internet, not on a private network, this
/// computer, or set aside for something special.
fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => public4(ip),
        IpAddr::V6(ip) => public6(ip),
    }
}

fn public4(ip: Ipv4Addr) -> bool {
    !matches!(
        ip.octets(),
        [0 | 10 | 127 | 224.., ..]
            | [100, 64..=127, ..]
            | [169, 254, ..]
            | [172, 16..=31, ..]
            | [192, 168, ..]
            | [192, 0, 0 | 2, _]
            | [192, 88, 99, _]
            | [198, 18 | 19, ..]
            | [198, 51, 100, _]
            | [203, 0, 113, _]
    )
}

fn public6(ip: Ipv6Addr) -> bool {
    let v4 = |high: u16, low: u16| {
        let ([a, b], [c, d]) = (high.to_be_bytes(), low.to_be_bytes());
        public4(Ipv4Addr::new(a, b, c, d))
    };
    match ip.segments() {
        // An IPv4 address written as IPv6, and as networks that only have
        // IPv6 reach one ("64:ff9b::"), and 6to4's.
        [0, 0, 0, 0, 0, 0xffff, high, low] => v4(high, low),
        [0x64, 0xff9b, 0, 0, 0, 0, high, low] => v4(high, low),
        [0x2002, high, low, ..] => v4(high, low),
        // Set aside: 2001::/23, 2001:db8::/32 and 3fff::/20.
        [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x3fff, 0..=0xfff, ..] => false,
        // All there is on the internet.
        [first, ..] => (0x2000..0x4000).contains(&first),
    }
}

/// A network this computer is on: its own address there, and how many bits
/// of it are the network's.
#[derive(Clone, Copy, Debug)]
struct Net {
    ip: IpAddr,
    bits: u8,
}

impl Net {
    ///
    /// With IPv6 a home can be given up to a /48, to split into networks of
    /// its own, and a system can say it's on one all by itself: no podcast is
    /// likely to be that near by.
    fn holds(&self, ip: IpAddr) -> bool {
        const HOME: u8 = 48;
        // As many leading bits the same.
        fn same(a: &[u8], b: &[u8], bits: u8) -> bool {
            let alike = a.iter().zip(b).map(|(a, b)| (a ^ b).leading_zeros());
            let mut leading = 0;
            for alike in alike {
                leading += alike;
                if alike < 8 {
                    break;
                }
            }
            leading >= u32::from(bits)
        }
        match (self.ip.to_canonical(), ip.to_canonical()) {
            (IpAddr::V4(a), IpAddr::V4(b)) => same(&a.octets(), &b.octets(), self.bits),
            (IpAddr::V6(a), IpAddr::V6(b)) => same(&a.octets(), &b.octets(), self.bits.min(HOME)),
            _ => false,
        }
    }
}

/// The networks this computer is on, by every address it has. At home, a
/// device can have a public address of its own.
#[cfg(unix)]
fn own_networks() -> std::io::Result<Vec<Net>> {
    let mut first: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: it's given somewhere to put the list, which is freed below.
    if unsafe { libc::getifaddrs(&raw mut first) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut own = Vec::new();
    let mut at = first;
    while !at.is_null() {
        // SAFETY: an entry in the list, which is only read.
        let one = unsafe { &*at };
        // SAFETY: both are null or a socket address, as the system made them.
        // The mask is of the same kind as the address, whatever it says.
        let net = unsafe {
            address_at(one.ifa_addr, None).map(|(ip, family)| Net {
                ip,
                bits: match address_at(one.ifa_netmask, Some(family)) {
                    Some((IpAddr::V4(mask), _)) => mask.to_bits().leading_ones() as u8,
                    Some((IpAddr::V6(mask), _)) => mask.to_bits().leading_ones() as u8,
                    None if ip.is_ipv4() => 32,
                    None => 128,
                },
            })
        };
        own.extend(net);
        at = one.ifa_next;
    }
    // SAFETY: the list from above, not used after this.
    unsafe { libc::freeifaddrs(first) };
    Ok(own)
}

/// On Windows it isn't known, so nothing is asked for.
#[cfg(not(unix))]
fn own_networks() -> std::io::Result<Vec<Net>> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// The internet address in a socket address, if it has one, and its family.
/// `family`: what it's to be read as, if not what it says.
///
/// # Safety
///
/// `at` is null, or a socket address of the family it's read as.
#[cfg(unix)]
unsafe fn address_at(
    at: *const libc::sockaddr,
    family: Option<libc::c_int>,
) -> Option<(IpAddr, libc::c_int)> {
    /// A copy of what's at `at`. A Mac can leave the zeros off the end of a
    /// mask, and says how long it is.
    unsafe fn whole<T>(at: *const libc::sockaddr) -> T {
        #[cfg(target_os = "macos")]
        let length = usize::from(unsafe { (*at).sa_len }).min(size_of::<T>());
        #[cfg(not(target_os = "macos"))]
        let length = size_of::<T>();
        let mut all = std::mem::MaybeUninit::<T>::zeroed();
        // SAFETY: no longer than either, and T is plain numbers.
        unsafe {
            std::ptr::copy_nonoverlapping(at.cast::<u8>(), all.as_mut_ptr().cast(), length);
            all.assume_init()
        }
    }
    if at.is_null() {
        return None;
    }
    // SAFETY: as the caller promises.
    unsafe {
        let family = family.unwrap_or_else(|| libc::c_int::from((*at).sa_family));
        let ip = match family {
            libc::AF_INET => {
                let v4: libc::sockaddr_in = whole(at);
                IpAddr::from(v4.sin_addr.s_addr.to_ne_bytes())
            }
            libc::AF_INET6 => {
                let v6: libc::sockaddr_in6 = whole(at);
                IpAddr::from(v6.sin6_addr.s6_addr)
            }
            _ => return None,
        };
        Some((ip, family))
    }
}

/// Whether a site at these addresses may be contacted: every one of them is
/// public, and on no network this computer is on.
fn may_contact(ips: &[IpAddr], own: &[Net]) -> bool {
    let fine = |ip: &IpAddr| public(*ip) && !own.iter().any(|net| net.holds(*ip));
    !ips.is_empty() && ips.iter().all(fine)
}

/// Whether requests here would go through a proxy, by the variables programs
/// go by, and by what `scutil --proxy` says on a Mac (`system`). A proxy looks
/// names up itself, so where it goes can't be checked; and it was set for a
/// reason, so it isn't gone round.
fn proxy_set(env: impl Fn(&str) -> Option<String>, system: Option<&str>) -> bool {
    const ON: [&str; 5] = [
        "HTTPSEnable",
        "HTTPEnable",
        "SOCKSEnable",
        "ProxyAutoConfigEnable",
        "ProxyAutoDiscoveryEnable",
    ];
    let by_env = ["https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"]
        .iter()
        .any(|name| env(name).is_some_and(|value| !value.is_empty()));
    let by_system = system.unwrap_or_default().lines().any(|line| {
        line.split_once(" : ")
            .is_some_and(|(name, value)| ON.contains(&name.trim()) && value.trim() != "0")
    });
    by_env || by_system
}

/// Until when to ask, and whether to give up now.
pub struct Ask<'a> {
    pub until: Instant,
    pub stop: &'a (dyn Fn() -> bool + Sync),
}

impl Ask<'_> {
    /// Whether there's no more to be done.
    pub fn over(&self) -> bool {
        (self.stop)() || Instant::now() >= self.until
    }
}

/// Why there's nothing to be had.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// It's an address, or leads to one, that isn't contacted.
    Refused,
    /// There's a proxy.
    Proxy,
    /// It isn't there, or not for us.
    Gone,
    TooBig,
    /// It didn't come, the second time either; or there's no telling whether
    /// it's safe to ask.
    Failed,
    /// Told to give up.
    Stopped,
}

/// What `get` works with.
struct Means<'a> {
    curl: &'a (dyn Fn() -> std::io::Result<Command> + Sync),
    /// The addresses a site has.
    names: &'a (dyn Fn(&str) -> Vec<IpAddr> + Sync),
    own: Vec<Net>,
    proxy: bool,
}

/// What's at `address`, if there's no more of it than `most` bytes.
pub fn get(address: &str, most: usize, ask: &Ask) -> Result<Vec<u8>, Trouble> {
    find(address, most, ask).map(|found| found.all)
}

/// What was at an address, and where that led.
#[derive(Debug, PartialEq, Eq)]
pub struct Found {
    pub all: Vec<u8>,
    /// Where it was in the end.
    pub at: Address,
    /// The same, if it has moved there for good.
    pub for_good: Option<Address>,
}

/// The same as `get`, and where it was in the end.
pub fn find(address: &str, most: usize, ask: &Ask) -> Result<Found, Trouble> {
    if (ask.stop)() {
        return Err(Trouble::Stopped);
    }
    if ask.over() {
        return Err(Trouble::Failed);
    }
    let means = Means {
        curl: &|| crate::program::command("curl"),
        names: &|site| look_up(site, ask),
        own: own_networks().map_err(|_| Trouble::Refused)?,
        proxy: proxy_here(ask)?,
    };
    get_with(&means, address, most, ask)
}

/// `proxy_set`, here and now. An error if it can't be told.
fn proxy_here(ask: &Ask) -> Result<bool, Trouble> {
    let env = |name: &str| std::env::var_os(name).map(|v| v.to_string_lossy().into_owned());
    let system = if cfg!(target_os = "macos") {
        // A scheduled job's PATH leaves out the folder it's in.
        let scutil = match crate::program::on_path("scutil") {
            true => "scutil",
            false => "/usr/sbin/scutil",
        };
        let mut scutil = crate::program::command(scutil).map_err(|_| Trouble::Failed)?;
        scutil.arg("--proxy");
        let said = run(&mut scutil, "", 64 * 1024, ONE_NAME, ask)?;
        if !said.status.success() {
            return Err(Trouble::Failed);
        }
        Some(String::from_utf8_lossy(&said.out).into_owned())
    } else {
        None
    };
    Ok(proxy_set(env, system.as_deref()))
}

/// The addresses the system has for a site, by its own tool for asking: the
/// answer curl would get.
fn look_up(site: &str, ask: &Ask) -> Vec<IpAddr> {
    let (tool, args): (_, &[&str]) = if cfg!(target_os = "macos") {
        ("dscacheutil", &["-q", "host", "-a", "name"])
    } else {
        ("getent", &["ahosts"])
    };
    let Ok(mut command) = crate::program::command(tool) else {
        return Vec::new();
    };
    command.args(args).arg(site);
    run(&mut command, "", 64 * 1024, ONE_NAME, ask)
        .map(|said| addresses_in(&String::from_utf8_lossy(&said.out)))
        .unwrap_or_default()
}

/// The addresses in what `dscacheutil` ("ip_address: 192.0.2.1") or `getent`
/// ("192.0.2.1 STREAM example.com") says, each once.
fn addresses_in(said: &str) -> Vec<IpAddr> {
    let mut found = Vec::new();
    for line in said.lines() {
        let address = ["ip_address:", "ipv6_address:"]
            .iter()
            .find_map(|label| line.strip_prefix(label))
            .unwrap_or(line);
        if let Some(Ok(ip)) = address.split_whitespace().next().map(str::parse)
            && !found.contains(&ip)
        {
            found.push(ip);
        }
    }
    found
}

/// What one request came to.
enum Came {
    All(Vec<u8>),
    /// It's somewhere else.
    Moved {
        to: String,
        for_good: bool,
    },
}

fn get_with(means: &Means, address: &str, most: usize, ask: &Ask) -> Result<Found, Trouble> {
    if means.proxy {
        return Err(Trouble::Proxy);
    }
    let mut at = Address::read(address).ok_or(Trouble::Refused)?;
    // Whether every move so far was, if there's been one.
    let mut for_good: Option<bool> = None;
    for _ in 0..=REDIRECTS {
        // Where it leads is looked up afresh each time, and curl kept to it:
        // the answer can be another a moment later.
        let ips = (means.names)(&at.site);
        if (ask.stop)() {
            return Err(Trouble::Stopped);
        }
        if ips.is_empty() {
            return Err(Trouble::Failed);
        }
        if !may_contact(&ips, &means.own) {
            return Err(Trouble::Refused);
        }
        let came = match request(means, &at, &ips, most, ask) {
            // A connection dropped, or a server in trouble, may be fine now.
            Err((Trouble::Failed, true)) => request(means, &at, &ips, most, ask),
            came => came,
        };
        match came.map_err(|(trouble, _)| trouble)? {
            Came::All(all) => {
                return Ok(Found {
                    all,
                    for_good: for_good.unwrap_or(false).then(|| at.clone()),
                    at,
                });
            }
            Came::Moved { to, for_good: this } => {
                at = at.join(&to).ok_or(Trouble::Refused)?;
                for_good = Some(for_good.unwrap_or(true) && this);
            }
        }
    }
    Err(Trouble::Failed)
}

/// Ask once. With what went wrong goes whether asking again might help.
fn request(
    means: &Means,
    at: &Address,
    ips: &[IpAddr],
    most: usize,
    ask: &Ask,
) -> Result<Came, (Trouble, bool)> {
    let failed = (Trouble::Failed, false);
    let left = ask.until.saturating_duration_since(Instant::now());
    if left < Duration::from_millis(100) {
        return Err(failed);
    }
    let mut curl = (means.curl)().map_err(|_| failed)?;
    // --disable: whatever a person has told their own curl to do, following
    // redirects to anywhere for one, isn't done here.
    curl.args(["--disable", "--config", "-"]);
    let time = left.min(ONE_REQUEST);
    let said = run(&mut curl, &told(at, ips, time), most, time, ask).map_err(|t| (t, false))?;
    let meta = String::from_utf8_lossy(&said.err);
    // After anything curl had to say of its own.
    let meta = meta.lines().last().unwrap_or_default().trim();
    let (status, next) = meta.split_once(' ').unwrap_or((meta, ""));
    match (said.status.code(), status.parse::<u16>().unwrap_or(0)) {
        (Some(0), 200..=299) => Ok(Came::All(said.out)),
        (Some(0), status @ (301 | 302 | 303 | 307 | 308)) => Ok(Came::Moved {
            to: next.to_string(),
            for_good: matches!(status, 301 | 308),
        }),
        (_, 400..=499) => Err((Trouble::Gone, false)),
        (_, 500..) => Err((Trouble::Failed, true)),
        // Couldn't connect, or was cut off. Not a timeout (28): that's been
        // waited for once.
        (Some(7 | 16 | 18 | 35 | 52 | 55 | 56 | 92), _) => Err((Trouble::Failed, true)),
        _ => Err(failed),
    }
}

/// What curl is told, on its input: any program can see what another was
/// started with.
fn told(at: &Address, ips: &[IpAddr], time: Duration) -> String {
    let ips: Vec<String> = ips
        .iter()
        .take(8)
        .map(|ip| match ip {
            IpAddr::V4(ip) => ip.to_string(),
            IpAddr::V6(ip) => format!("[{ip}]"),
        })
        .collect();
    format!(
        "silent\n\
         url = \"{}\"\n\
         resolve = \"{}:443:{}\"\n\
         noproxy = \"*\"\n\
         proto = \"=https\"\n\
         connect-timeout = 5\n\
         max-time = {}\n\
         globoff\n\
         compressed\n\
         user-agent = \"Transclip/{} (+https://github.com/Cjpowis/transclip)\"\n\
         write-out = \"%{{stderr}}%{{http_code}} %{{redirect_url}}\"\n",
        at.url(),
        at.site,
        ips.join(","),
        // Whole seconds: an older curl reads "2.5" as the language does.
        time.as_secs() + 1,
        env!("CARGO_PKG_VERSION"),
    )
}

/// How a program ended, and what it said.
struct Ran {
    status: ExitStatus,
    out: Vec<u8>,
    err: Vec<u8>,
}

/// Run a program, given `input`, until it ends, `time` is up or it's to stop.
/// It's ended as soon as it has said more than `most`: what comes compressed
/// can be a thousand times bigger than it was.
fn run(
    command: &mut Command,
    input: &str,
    most: usize,
    time: Duration,
    ask: &Ask,
) -> Result<Ran, Trouble> {
    let mut program = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| Trouble::Failed)?;
    // Few enough bytes to fit in the pipe. It may have ended already.
    if let Some(mut stdin) = program.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
    }
    // Read on threads of their own, so that this one can give up. Only a few
    // pieces wait to be taken, so a program can't get far ahead.
    let (send, pieces) = mpsc::sync_channel::<Vec<u8>>(4);
    let out = program.stdout.take();
    std::thread::spawn(move || {
        let Some(mut out) = out else { return };
        let mut piece = vec![0; 64 * 1024];
        while let Ok(n @ 1..) = out.read(&mut piece) {
            if send.send(piece[..n].to_vec()).is_err() {
                return;
            }
        }
    });
    let err = program.stderr.take();
    let err = std::thread::spawn(move || {
        let mut said = Vec::new();
        if let Some(err) = err {
            let _ = err.take(64 * 1024).read_to_end(&mut said);
        }
        said
    });
    let started = Instant::now();
    let mut out = Vec::new();
    let trouble = loop {
        match pieces.recv_timeout(Duration::from_millis(50)) {
            Ok(piece) => out.extend(piece),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break None,
        }
        if (ask.stop)() {
            break Some(Trouble::Stopped);
        }
        if out.len() > most {
            break Some(Trouble::TooBig);
        }
        if started.elapsed() > time || Instant::now() > ask.until {
            break Some(Trouble::Failed);
        }
    };
    if trouble.is_some() {
        let _ = program.kill();
    }
    let status = program.wait().map_err(|_| Trouble::Failed)?;
    // If it was stopped with everything else, go no further (audit B1).
    crate::cleanup::after_helper(status, false);
    match trouble {
        Some(trouble) => Err(trouble),
        None if (ask.stop)() => Err(Trouble::Stopped),
        None => Ok(Ran {
            status,
            out,
            err: err.join().unwrap_or_default(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_public_https_addresses_are_read() {
        let long = format!("https://good.com/{}", "a".repeat(4096));
        for refused in [
            "https://127.0.0.1/",
            "https://2130706433/",
            "https://0x7f000001/",
            "https://0x7f.0.0.1/",
            "https://127.1/",
            "https://017700000001/",
            "https://[::1]/",
            "https://[::ffff:192.168.1.1]/",
            "https://localhost/",
            "https://nas/",
            "https://router.local/",
            "https://x.home.arpa/",
            "https://good.com@192.168.1.1/",
            r"https://good.com\@192.168.1.1/",
            "https://good.com:8443/",
            "https://１２７.０.０.１/",
            "https://good.com%2f@evil.com/",
            "https://good.com/a\nHost: x",
            "https://good.com/a b",
            "https://good.com/\"",
            "https://good.com./",
            "https://-good.com/",
            "https:///x",
            "file:///etc/passwd",
            "ftp://good.com/",
            "good.com/x",
            "",
            &long,
        ] {
            assert_eq!(Address::read(refused), None, "{refused:?}");
        }
        for (written, site, rest, url) in [
            (
                "HTTPS://Good.COM/P?Q=1#z",
                "good.com",
                "/P?Q=1",
                "https://good.com/P?Q=1",
            ),
            (
                "https://good.com:443/x",
                "good.com",
                "/x",
                "https://good.com/x",
            ),
            (
                "https://good.com?x=1",
                "good.com",
                "?x=1",
                "https://good.com/?x=1",
            ),
            ("https://good.com", "good.com", "", "https://good.com/"),
            // Asked for securely, whatever the feed says.
            (
                "http://good.com/feed",
                "good.com",
                "/feed",
                "https://good.com/feed",
            ),
            (
                "http://good.com:80/feed",
                "good.com",
                "/feed",
                "https://good.com/feed",
            ),
            (
                "https://a_b.good.com/",
                "a_b.good.com",
                "/",
                "https://a_b.good.com/",
            ),
            (
                "https://xn--caf-dma.com/",
                "xn--caf-dma.com",
                "/",
                "https://xn--caf-dma.com/",
            ),
        ] {
            let read = Address::read(written).unwrap_or_else(|| panic!("{written}"));
            assert_eq!((read.site.as_str(), read.rest.as_str()), (site, rest));
            assert_eq!(read.url(), url);
        }
    }

    /// Darknet Diaries' feed says it's at the first; Apple, at the second.
    #[test]
    fn addresses_asked_for_the_same_way_are_the_same() {
        let read = |at: &str| Address::read(at).unwrap();
        for (one, other, same) in [
            ("https://good.com", "https://good.com/", true),
            ("https://good.com?a=1", "HTTP://Good.com/?a=1#top", true),
            ("https://good.com/feed", "https://good.com/feed/", false),
            ("https://good.com/feed", "https://good.com/Feed", false),
            ("https://good.com/", "https://www.good.com/", false),
        ] {
            assert_eq!(read(one) == read(other), same, "{one} {other}");
        }
    }

    #[test]
    fn another_address_is_read_from_where_it_was_found() {
        let from = Address::read("https://a.com/one/two.m3u8?k=1").unwrap();
        for (next, url) in [
            ("https://b.com/x", Some("https://b.com/x")),
            ("http://b.com/x", Some("https://b.com/x")),
            ("//b.com/x", Some("https://b.com/x")),
            ("/x?y", Some("https://a.com/x?y")),
            ("three.m3u8?z", Some("https://a.com/one/three.m3u8?z")),
            ("sub/three", Some("https://a.com/one/sub/three")),
            ("http://10.0.0.1/", None),
            ("file:///etc/passwd", None),
            ("data:text/plain,x", None),
            ("a b", None),
        ] {
            assert_eq!(from.join(next).map(|a| a.url()).as_deref(), url, "{next}");
        }
    }

    fn ip(written: &str) -> IpAddr {
        written.parse().unwrap()
    }

    #[test]
    fn private_and_special_addresses_are_not_public() {
        for private in "10.0.0.1 172.16.5.4 172.31.255.255 192.168.1.1 127.0.0.1 \
                        169.254.169.254 100.64.0.1 0.0.0.0 224.0.0.1 255.255.255.255 \
                        198.18.0.1 192.0.2.1 198.51.100.1 203.0.113.1 ::1 :: fe80::1 \
                        fd00::1 fc00::1 ff02::1 ::ffff:10.0.0.1 64:ff9b::c0a8:101 \
                        2002:c0a8:101::1 2001:db8::1 ::10.0.0.1"
            .split_whitespace()
        {
            assert!(!public(ip(private)), "{private}");
        }
        for open in "8.8.8.8 172.15.0.1 172.32.0.1 100.63.0.1 100.128.0.1 151.101.1.1 \
                     2606:4700::1111 2a00:1450:4009::200e 64:ff9b::808:808 ::ffff:8.8.8.8"
            .split_whitespace()
        {
            assert!(public(ip(open)), "{open}");
        }
    }

    fn net(of: &str, bits: u8) -> Net {
        Net { ip: ip(of), bits }
    }

    /// The sizes are the system's: guessing /24 would be wrong both ways. But
    /// with IPv6 a home is given up to a /48, in networks of its own (one for
    /// guests, say), and a system can say it's on one with nobody else.
    #[test]
    fn a_network_is_as_big_as_the_system_says() {
        for (n, other, held) in [
            (net("2a00:1:2:3::5", 48), "2a00:1:2:ffff::9", true),
            (net("2a00:1:2:3::5", 64), "2a00:1:2:4::9", true),
            (net("2a00:1:2:3::5", 128), "2a00:1:2:3::6", true),
            (net("2a00:1:2:3::5", 64), "2a00:1:3:3::5", false),
            (net("2a00:1:2:3::5", 32), "2a00:1:3:3::5", true),
            (net("81.2.69.17", 28), "81.2.69.30", true),
            (net("81.2.69.17", 28), "81.2.69.33", false),
            (net("81.2.69.17", 22), "81.2.71.1", true),
            (net("81.2.69.17", 32), "81.2.69.18", false),
            (net("81.2.69.17", 32), "81.2.69.17", true),
            (net("0.0.0.0", 0), "8.8.8.8", true),
            // One kind of address isn't on the other's network, unless it's
            // the same address written the other way.
            (net("0.0.0.0", 0), "2606:4700::1111", false),
            (net("81.2.69.17", 28), "::ffff:81.2.69.30", true),
        ] {
            assert_eq!(n.holds(ip(other)), held, "{n:?} {other}");
        }
    }

    #[test]
    fn one_bad_address_among_good_ones_is_enough() {
        let (good, bad) = (ip("8.8.8.8"), ip("10.0.0.1"));
        let home = [net("81.2.69.17", 28)];
        assert!(may_contact(&[good], &home));
        assert!(may_contact(&[good, ip("2606:4700::1111")], &[]));
        assert!(!may_contact(&[good, bad], &home));
        assert!(!may_contact(&[good, ip("81.2.69.20")], &home));
        assert!(!may_contact(&[], &home));
    }

    #[cfg(unix)]
    #[test]
    fn this_computers_own_networks_are_found() {
        let own = own_networks().unwrap();
        let loopback = own.iter().find(|n| n.ip == ip("127.0.0.1"));
        assert_eq!(loopback.map(|n| n.bits), Some(8), "{own:?}");
    }

    #[test]
    fn a_proxy_is_noticed_however_it_is_set() {
        let none = |_: &str| None;
        for name in ["https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"] {
            let env = |asked: &str| (asked == name).then(|| "http://127.0.0.1:1".to_string());
            assert!(proxy_set(env, None), "{name}");
            let empty = |asked: &str| (asked == name).then(String::new);
            assert!(!proxy_set(empty, None), "{name}");
        }
        for on in [
            "HTTPSEnable",
            "HTTPEnable",
            "SOCKSEnable",
            "ProxyAutoConfigEnable",
            "ProxyAutoDiscoveryEnable",
        ] {
            let said = |n: u8| format!("<dictionary> {{\n  FTPPassive : 1\n  {on} : {n}\n}}\n");
            assert!(proxy_set(none, Some(&said(1))), "{on}");
            assert!(!proxy_set(none, Some(&said(0))), "{on}");
        }
        // The owner's Mac, with none.
        let mac = "<dictionary> {\n  ExceptionsList : <array> {\n    0 : *.local\n    1 : 169.254/16\n  }\n  FTPPassive : 1\n}\n";
        assert!(!proxy_set(none, Some(mac)));
        assert!(!proxy_set(none, None));
    }

    #[test]
    fn a_names_addresses_are_read_as_each_system_says_them() {
        let mac = "name: e673.dsce9.akamaiedge.net\nalias: itunes.apple.com \nipv6_address: 2a02:26f0:fd00:a82::2a1\nipv6_address: fe80::1%en0\n\nname: x\nip_address: 104.20.23.154\nip_address: 104.20.23.154\n";
        assert_eq!(
            addresses_in(mac),
            [ip("2a02:26f0:fd00:a82::2a1"), ip("104.20.23.154")]
        );
        let linux = "104.20.23.154   STREAM example.com\n104.20.23.154   DGRAM  \n2606:4700:10::6814:179a STREAM \n";
        assert_eq!(
            addresses_in(linux),
            [ip("104.20.23.154"), ip("2606:4700:10::6814:179a")]
        );
        assert!(addresses_in("").is_empty());
    }

    /// A stand-in curl, that does what the address says, and what it was
    /// started with and given.
    #[cfg(unix)]
    struct Curl {
        dir: tempfile::TempDir,
    }

    #[cfg(unix)]
    impl Curl {
        const DOES: &str = r#"#!/bin/sh
here=$(dirname "$0")
echo "$*" >> "$here/args"
cat > "$here/input.$$"
url=$(sed -n 's/^url = "\(.*\)"$/\1/p' "$here/input.$$")
cat "$here/input.$$" >> "$here/inputs"
times=$(grep -cF "url = \"$url\"" "$here/inputs")
echo "$$" > "$here/pid"
case $url in
*/go/30*) rest=${url#*/go/}; printf '%s https://www.site.com/go/%s' "${rest%%/*}" "${rest#*/}" >&2 ;;
*/for-ever) while :; do echo "and on and on and on and on and on and on and on"; done ;;
*/hangs) exec sleep 60 ;;
*/to-an-address) printf '302 http://10.0.0.1/' >&2 ;;
*/to-a-private-name) printf '302 https://inside.site.com/x' >&2 ;;
*/to-plain-http) printf '301 http://other.site.com/next' >&2 ;;
*/round-and-round) printf '302 %s' "$url" >&2 ;;
*/busy-once) if [ "$times" = 1 ]; then printf '503 ' >&2; else printf hello; printf '200 ' >&2; fi ;;
*/busy) printf '503 ' >&2 ;;
*/missing) printf '404 ' >&2 ;;
*/dropped) printf 'hel'; printf '200 ' >&2; exit 18 ;;
*/too-slow) printf '000 ' >&2; exit 28 ;;
*/grumbles) echo 'Warning: <stdin>:6: something about a number' >&2; printf hello; printf '200 ' >&2 ;;
*) printf hello; printf '200 ' >&2 ;;
esac
"#;

        fn new() -> Curl {
            use std::os::unix::fs::PermissionsExt;
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("curl");
            std::fs::write(&path, Curl::DOES).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            Curl { dir }
        }

        fn read(&self, file: &str) -> String {
            std::fs::read_to_string(self.dir.path().join(file)).unwrap_or_default()
        }

        /// The addresses it was asked for.
        fn asked(&self) -> Vec<String> {
            let line = |l: &str| Some(l.strip_prefix("url = \"")?.strip_suffix('"')?.to_string());
            self.read("inputs").lines().filter_map(line).collect()
        }

        fn get_with(&self, proxy: bool, address: &str, most: usize, stop: Stop) -> Got {
            self.find(proxy, address, most, stop).map(|found| found.all)
        }

        fn find(
            &self,
            proxy: bool,
            address: &str,
            most: usize,
            stop: Stop,
        ) -> Result<Found, Trouble> {
            // By the shell. Run as a program it could be refused, just after it's
            // written: another test starting one has a copy of it open.
            let curl = || {
                let mut curl = Command::new("/bin/sh");
                curl.arg(self.dir.path().join("curl"));
                Ok(curl)
            };
            let names = |site: &str| match site {
                "www.site.com" => vec![ip("93.184.215.14"), ip("2606:4700::1111")],
                "other.site.com" => vec![ip("93.184.215.15")],
                "inside.site.com" => vec![ip("93.184.215.16"), ip("192.168.1.1")],
                "next-door.site.com" => vec![ip("81.2.69.20")],
                _ => vec![],
            };
            let means = Means {
                curl: &curl,
                names: &names,
                own: vec![net("81.2.69.17", 28)],
                proxy,
            };
            let ask = Ask {
                until: Instant::now() + Duration::from_secs(20),
                stop,
            };
            get_with(&means, address, most, &ask)
        }

        fn get(&self, address: &str) -> Got {
            self.get_with(false, address, 1000, &|| false)
        }

        /// The last one started has ended.
        fn gone(&self) -> bool {
            let pid: i32 = self.read("pid").trim().parse().unwrap();
            let start = Instant::now();
            // SAFETY: signal 0 only asks whether it's there.
            while unsafe { libc::kill(pid, 0) } == 0 {
                if start.elapsed() > Duration::from_secs(3) {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            true
        }
    }

    type Got = Result<Vec<u8>, Trouble>;
    type Stop<'a> = &'a (dyn Fn() -> bool + Sync);

    /// Any program can see what another was started with.
    #[cfg(unix)]
    #[test]
    fn an_address_goes_to_curl_by_its_input_and_not_its_arguments() {
        let curl = Curl::new();
        assert_eq!(
            curl.get("https://www.site.com/x?token=CODE"),
            Ok(b"hello".to_vec())
        );
        assert_eq!(curl.read("args"), "--disable --config -\n");
        assert_eq!(curl.asked(), ["https://www.site.com/x?token=CODE"]);
        let given = curl.read("inputs");
        for line in [
            "noproxy = \"*\"",
            "proto = \"=https\"",
            "connect-timeout = 5",
            "globoff",
            "compressed",
            "silent",
        ] {
            assert!(given.lines().any(|l| l == line), "{line}: {given}");
        }
        assert!(given.contains("user-agent = \"Transclip/"), "{given}");
        assert!(!given.contains("location"), "{given}");
    }

    #[cfg(unix)]
    #[test]
    fn curl_is_told_the_addresses_that_were_checked() {
        let curl = Curl::new();
        curl.get("https://www.site.com/x").unwrap();
        let line = "resolve = \"www.site.com:443:93.184.215.14,[2606:4700::1111]\"";
        assert!(
            curl.read("inputs").contains(line),
            "{}",
            curl.read("inputs")
        );
    }

    #[cfg(unix)]
    #[test]
    fn nothing_private_is_ever_asked() {
        for address in [
            "https://inside.site.com/",
            "https://next-door.site.com/",
            "https://192.168.1.1/",
        ] {
            let curl = Curl::new();
            assert_eq!(curl.get(address), Err(Trouble::Refused), "{address}");
            assert_eq!(curl.read("args"), "", "{address}");
        }
        // One there's no such site as isn't private.
        assert_eq!(
            Curl::new().get("https://nobody.site.com/"),
            Err(Trouble::Failed)
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_redirect_is_checked_like_the_first_address() {
        for (path, got, asked) in [
            ("to-an-address", Err(Trouble::Refused), 1),
            ("to-a-private-name", Err(Trouble::Refused), 1),
            ("to-plain-http", Ok(b"hello".to_vec()), 2),
            ("round-and-round", Err(Trouble::Failed), 6),
        ] {
            let curl = Curl::new();
            let address = format!("https://www.site.com/{path}");
            assert_eq!(curl.get(&address), got, "{path}");
            let addresses = curl.asked();
            assert_eq!(addresses.len(), asked, "{addresses:?}");
            assert!(addresses.iter().all(|a| a.starts_with("https://")));
        }
    }

    #[cfg(unix)]
    #[test]
    fn only_permanent_moves_count() {
        for (path, for_good) in [
            ("go/301/end", true),
            ("go/308/end", true),
            ("go/301/308/end", true),
            ("go/302/end", false),
            ("go/303/end", false),
            ("go/307/end", false),
            ("go/301/302/end", false),
            ("go/302/301/end", false),
            ("end", false),
        ] {
            let curl = Curl::new();
            let address = format!("https://www.site.com/{path}");
            let found = curl.find(false, &address, 1000, &|| false).unwrap();
            let last = curl.asked().pop().unwrap();
            assert!(last.ends_with("/end") && found.at.url() == last, "{last}");
            let there = for_good.then_some(last);
            assert_eq!(found.for_good.map(|at| at.url()), there, "{path}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn it_stops_reading_when_there_is_too_much() {
        let curl = Curl::new();
        let start = Instant::now();
        assert_eq!(
            curl.get("https://www.site.com/for-ever"),
            Err(Trouble::TooBig)
        );
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(curl.gone());
        // As much as there may be, and no more.
        let curl = Curl::new();
        let exactly = curl.get_with(false, "https://www.site.com/", 5, &|| false);
        assert_eq!(exactly, Ok(b"hello".to_vec()));
        let less = curl.get_with(false, "https://www.site.com/", 4, &|| false);
        assert_eq!(less, Err(Trouble::TooBig));
    }

    #[cfg(unix)]
    #[test]
    fn a_server_in_trouble_is_asked_once_more_and_a_missing_file_is_not() {
        for (path, got, times) in [
            ("busy-once", Ok(b"hello".to_vec()), 2),
            ("busy", Err(Trouble::Failed), 2),
            ("dropped", Err(Trouble::Failed), 2),
            ("too-slow", Err(Trouble::Failed), 1),
            ("missing", Err(Trouble::Gone), 1),
            ("grumbles", Ok(b"hello".to_vec()), 1),
        ] {
            let curl = Curl::new();
            let address = format!("https://www.site.com/{path}");
            assert_eq!(curl.get(&address), got, "{path}");
            assert_eq!(curl.asked().len(), times, "{path}");
        }
    }

    /// Not even to find out where it is.
    #[test]
    fn nothing_is_started_once_it_is_over() {
        let address = "https://www.site.com/";
        let later = Instant::now() + Duration::from_secs(20);
        for (until, stopped, trouble) in [
            (later, true, Trouble::Stopped),
            (Instant::now(), false, Trouble::Failed),
        ] {
            let stop = || stopped;
            let ask = Ask { until, stop: &stop };
            assert!(ask.over());
            let start = Instant::now();
            assert_eq!(get(address, 1000, &ask), Err(trouble));
            assert!(start.elapsed() < Duration::from_millis(5));
        }
    }

    #[cfg(unix)]
    #[test]
    fn it_gives_up_at_once_when_told_to() {
        let curl = Curl::new();
        let start = Instant::now();
        let stop = move || start.elapsed() > Duration::from_millis(300);
        let got = curl.get_with(false, "https://www.site.com/hangs", 1000, &stop);
        assert_eq!(got, Err(Trouble::Stopped));
        assert!(start.elapsed() < Duration::from_millis(1300));
        assert!(curl.gone());
    }

    #[cfg(unix)]
    #[test]
    fn nothing_is_asked_with_a_proxy_set() {
        let curl = Curl::new();
        let got = curl.get_with(true, "https://www.site.com/", 1000, &|| false);
        assert_eq!(got, Err(Trouble::Proxy));
        assert_eq!(curl.read("args"), "");
    }
}
