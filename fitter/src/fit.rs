//! Changes a copy of a server's disk so that it runs on Virtax. It runs in a helper machine there.
//!
//! What it writes over is kept in the copy, under `/etc/touchdown/before`.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::CString;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use touchdown_fitter::compare::OF_THE_OLD_HOST;
use touchdown_fitter::facts::{Card, Facts};
use touchdown_fitter::settings::{self, Place};

/// Where the copy's root goes in the helper machine.
const ROOT: &str = "/touchdown/copy";
/// Our own things in the copy.
const OURS: &str = "/etc/touchdown";
/// Not where programs belong, but other folders may be on a disk that is missing when it has to tell just that.
const PROGRAM: &str = "/etc/touchdown/fitter";

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Order {
    /// What the old server was seen to be.
    pub facts: Facts,
    /// The kernel's name of the disk there, such as `sda`.
    pub disk: String,
    /// Changes nothing but what is needed to start it and to hear from it.
    pub bare: bool,
    /// Has the copy say over its serial port what it sees.
    pub report: bool,
    /// Commands that have to succeed in the copy.
    pub checks: Vec<String>,
    /// The user's own changes, as commands for a shell in the copy.
    pub fixes: Vec<String>,
    /// The copy's partitions by number, with all the names they have. Filled in here.
    pub partitions: BTreeMap<u32, BTreeSet<String>>,
}

/// Fits the disk that has this serial number, and answers what was changed.
pub fn fit(serial: &str, mut order: Order) -> Result<Vec<String>> {
    let disk = disk(serial)?;
    let partitions = partitions(&disk)?;
    fs::create_dir_all(ROOT)?;
    let mut mounted = Mounted::default();
    let is_root = |device: &PathBuf| {
        mount(Some(device), ROOT, Some("ext4"), 0).is_ok() && {
            let has = |path: &str| Path::new(ROOT).join(path).exists();
            let found = has("etc/fstab") && (has("etc/os-release") || has("usr/lib/os-release"));
            found || {
                let _ = unmount(ROOT);
                false
            }
        }
    };
    ensure!(
        partitions.values().any(is_root),
        "found no Linux system on an ext4 partition of the copy, which has {} partitions",
        partitions.len()
    );
    mounted.0.push(ROOT.into());
    for part in ["/dev", "/proc", "/sys"] {
        let at = format!("{ROOT}{part}");
        mount(Some(Path::new(part)), &at, None, libc::MS_BIND)?;
        mounted.0.push(at);
    }
    for (number, device) in &partitions {
        order.partitions.insert(*number, names(device)?);
    }

    // The rest happens with the copy as the whole world, so that its links lead where they lead there.
    let mut inside = Command::new("/proc/self/exe");
    inside.arg("inside").stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut inside = in_the_copy(&mut inside).spawn().context("starting in the copy")?;
    inside.stdin.take().context("no way in")?.write_all(&serde_json::to_vec(&order)?)?;
    let said = inside.wait_with_output()?;
    let changes: Result<Vec<String>, String> =
        serde_json::from_slice(&said.stdout).context("the fitting ended early")?;
    // Nothing of it may be only in this machine's memory when the disk is taken away.
    mounted.end()?;
    changes.map_err(anyhow::Error::msg)
}

/// What was mounted, in this order.
#[derive(Default)]
struct Mounted(Vec<String>);

impl Mounted {
    fn end(mut self) -> Result<()> {
        for _ in 0..50 {
            // Something that was started in the copy, by a fix of the user's perhaps, and has not ended.
            for process in fs::read_dir("/proc")?.flatten() {
                let id = process.file_name().to_str().and_then(|id| id.parse().ok());
                if let (Some(id), Ok(root)) = (id, fs::read_link(process.path().join("root")))
                    && root == Path::new(ROOT)
                {
                    // SAFETY: a signal to a process that lives in the copy, and in nothing else.
                    unsafe { libc::kill(id, libc::SIGKILL) };
                }
            }
            // The copy may have mounted its `/boot` inside.
            let all = fs::read_to_string("/proc/self/mounts")?;
            let inside = all.lines().filter_map(|line| line.split(' ').nth(1)).filter(|at| at.starts_with(ROOT));
            for at in inside.collect::<Vec<_>>().into_iter().rev() {
                let _ = unmount(at);
            }
            if !fs::read_to_string("/proc/self/mounts")?.contains(ROOT) {
                self.0.clear();
                return Ok(());
            }
            thread::sleep(Duration::from_millis(100));
        }
        bail!("the copy is still in use after the fitting");
    }
}

impl Drop for Mounted {
    fn drop(&mut self) {
        for at in self.0.iter().rev() {
            let _ = unmount(at);
        }
    }
}

fn in_the_copy(command: &mut Command) -> &mut Command {
    let enter = || {
        std::os::unix::fs::chroot(ROOT)?;
        std::env::set_current_dir("/")
    };
    // SAFETY: between fork and exec it only makes two system calls, with paths that were there before.
    unsafe { command.pre_exec(enter) }
}

/// The disk of this serial number, which Virtax sets to the block's name. Or of this path.
pub fn disk(serial: &str) -> Result<PathBuf> {
    if serial.starts_with("/dev/") {
        return Ok(serial.into());
    }
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(10) {
        for disk in fs::read_dir("/sys/block")?.flatten() {
            let own = fs::read_to_string(disk.path().join("serial")).unwrap_or_default();
            let device = Path::new("/dev").join(disk.file_name());
            if own.trim() == serial && device.exists() {
                return Ok(device);
            }
        }
        thread::sleep(Duration::from_millis(20));
    }
    bail!("no disk called {serial} came");
}

fn partitions(disk: &Path) -> Result<BTreeMap<u32, PathBuf>> {
    let name = disk.file_name().context("a disk without a name")?;
    let began = Instant::now();
    loop {
        let mut all = BTreeMap::new();
        for part in fs::read_dir(Path::new("/sys/block").join(name))?.flatten() {
            if let Ok(number) = fs::read_to_string(part.path().join("partition")) {
                all.insert(number.trim().parse()?, Path::new("/dev").join(part.file_name()));
            }
        }
        // The kernel reads the table a moment after the disk came.
        if !all.is_empty() && all.values().all(|device| device.exists()) {
            return Ok(all);
        }
        ensure!(began.elapsed() < Duration::from_secs(5), "the copy has no partitions");
        thread::sleep(Duration::from_millis(20));
    }
}

/// All names by which a partition can be asked for, as the server's own tools know them.
fn names(device: &Path) -> Result<BTreeSet<String>> {
    let mut blkid = Command::new("blkid");
    let blkid = blkid.args(["-c", "/dev/null", "-o", "export"]).arg(device).env("PATH", PATH);
    let said = in_the_copy(blkid).output().context("the copy has no blkid")?;
    let known = ["UUID", "LABEL", "PARTUUID", "PARTLABEL"];
    let said = String::from_utf8_lossy(&said.stdout).into_owned();
    let named = |line: &&str| line.split_once('=').is_some_and(|(kind, _)| known.contains(&kind));
    Ok(said.lines().filter(named).map(|line| line.replace('\\', "")).collect())
}

fn mount(what: Option<&Path>, at: &str, kind: Option<&str>, flags: libc::c_ulong) -> Result<()> {
    let text = |text: &str| CString::new(text).context("a path with a nought in it");
    let what_text = text(what.and_then(Path::to_str).unwrap_or("none"))?;
    let (at_text, kind_text) = (text(at)?, text(kind.unwrap_or("none"))?);
    // SAFETY: the three texts end with a nought and outlive the call, and no data is given.
    let done =
        unsafe { libc::mount(what_text.as_ptr(), at_text.as_ptr(), kind_text.as_ptr(), flags, std::ptr::null()) };
    ensure!(done == 0, "mounting {what_text:?} at {at}: {}", std::io::Error::last_os_error());
    Ok(())
}

fn unmount(at: &str) -> Result<()> {
    let text = CString::new(at)?;
    // SAFETY: the text ends with a nought and outlives the call.
    ensure!(unsafe { libc::umount2(text.as_ptr(), 0) } == 0, "{at}: {}", std::io::Error::last_os_error());
    Ok(())
}

const PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/// Whether the copy has a program.
fn has(program: &str) -> bool {
    PATH.split(':').any(|folder| Path::new(folder).join(program).exists())
}

/// Runs a command of the copy, and answers what it wrote.
fn run(words: &[&str]) -> Result<String> {
    let ran = Command::new(words[0])
        .args(&words[1..])
        .env_clear()
        .envs([("PATH", PATH), ("LC_ALL", "C"), ("DEBIAN_FRONTEND", "noninteractive"), ("HOME", "/root")])
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("the copy has no {}", words[0]))?;
    let said = String::from_utf8_lossy(&[ran.stdout, ran.stderr].concat()).into_owned();
    ensure!(ran.status.success(), "`{}`: {}", words.join(" "), said.trim().lines().last().unwrap_or("it says nothing"));
    Ok(said)
}

/// Writes a file, and keeps what was there before.
fn write(path: &str, text: impl AsRef<[u8]>, mode: u32) -> Result<()> {
    let before = PathBuf::from(format!("{OURS}/before{path}"));
    if let Ok(old) = fs::metadata(path)
        && !path.starts_with(OURS)
        && !before.exists()
    {
        fs::create_dir_all(before.parent().context("no folder")?)?;
        fs::copy(path, &before)?;
        fs::set_permissions(&before, old.permissions())?;
    }
    if let Some(folder) = Path::new(path).parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(path, text).with_context(|| path.to_owned())?;
    Ok(fs::set_permissions(path, fs::Permissions::from_mode(mode))?)
}

/// Writes a file that is there already, with the rights that it has.
fn change(path: &str, text: &str) -> Result<()> {
    write(path, text, fs::metadata(path)?.permissions().mode() & 0o7777)
}

fn read(path: &str) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

fn files(folder: &str, ending: &str) -> Vec<String> {
    let all = fs::read_dir(folder).into_iter().flatten().flatten().map(|file| file.path());
    let mut all: Vec<String> = all.filter_map(|path| path.to_str().map(str::to_owned)).collect();
    all.retain(|path| path.ends_with(ending) && Path::new(path).is_file());
    all.sort();
    all
}

/// What happens with the copy as the whole world.
pub fn inside(order: &Order) -> Result<Vec<String>> {
    let mut changes = Vec::new();
    let place = |what: &str| placed(order, what);
    let table = read("/etc/fstab");
    let words = table.lines().filter(|line| !line.trim_start().starts_with('#')).map(str::split_whitespace);
    let on_its_own = words.map(Iterator::collect).find(|words: &Vec<&str>| words.get(1) == Some(&"/boot"));
    if let Some(words) = on_its_own {
        let what = words[0].replace('"', "");
        let what = match place(&what) {
            Place::Renamed(name) => name,
            _ => what,
        };
        run(&["mount", &what, "/boot"])?;
    }
    if !order.bare {
        let (text, said) = settings::fstab(&read("/etc/fstab"), place);
        if !said.is_empty() {
            change("/etc/fstab", &text)?;
            changes.extend(said);
        }
        network(&order.facts, &mut changes)?;
        old_address(&order.facts, &mut changes)?;
        old_host(&mut changes)?;
        drivers(&order.facts, &mut changes)?;
    }
    boot(place, &mut changes)?;
    for fix in &order.fixes {
        run(&["/bin/sh", "-c", fix]).with_context(|| format!("the fix `{fix}`"))?;
        changes.push(format!("ran `{fix}`"));
    }
    if order.report {
        report(&order.checks)?;
    }
    Ok(changes)
}

fn placed(order: &Order, what: &str) -> Place {
    // `/dev/disk/by-uuid/x` is another way to write `UUID=x`.
    let by = what.strip_prefix("/dev/disk/by-").and_then(|rest| rest.split_once('/'));
    let name = by.map_or_else(|| what.to_owned(), |(kind, name)| format!("{}={name}", kind.to_uppercase()));
    if order.partitions.values().any(|names| names.contains(&name)) {
        return Place::Here;
    }
    let was = order.facts.fstab.iter().find(|wanted| wanted.what == what).map(|wanted| wanted.device.clone());
    let was = was.or_else(|| what.strip_prefix("/dev/").map(str::to_owned)).unwrap_or_default();
    let number = was.strip_prefix(&order.disk).filter(|_| !order.disk.is_empty());
    let number = number.and_then(|rest| rest.trim_start_matches('p').parse().ok());
    let names = number.and_then(|number: u32| order.partitions.get(&number));
    match names.and_then(|names| names.iter().find(|name| name.starts_with("UUID=")).or(names.first())) {
        Some(name) => Place::Renamed(name.clone()),
        None => Place::Gone,
    }
}

fn network(facts: &Facts, changes: &mut Vec<String>) -> Result<()> {
    let card = facts.card.as_ref().context("the old server has no network card with a way out")?;
    ensure!(card.real, "the old server's way out is {}, a bridge or a bond, which is not supported yet", card.name);
    let name = &card.name;
    // Virtax gives one card, and firewalls and programs know the old one by its name.
    let link = format!("[Match]\nType=ether\nDriver=virtio_net\n\n[Link]\nName={name}\n");
    write("/etc/systemd/network/00-00-touchdown.link", link, 0o644)?;
    changes.push(format!("the network card is called {name}, as before"));

    if asks(card)? {
        changes.push(format!("{name} asks for its address, as Virtax gives one"));
    }
    Ok(())
}

/// Has whatever sets up the card ask for an address, and answers whether anything had to change for that.
fn asks(card: &Card) -> Result<bool> {
    let (name, mut changed, mut known) = (card.name.as_str(), false, false);
    for path in files("/etc/netplan", ".yaml") {
        let old = read(&path);
        if let Some(new) = settings::netplan(&old, name, &card.hardware).with_context(|| path.clone())? {
            known = true;
            if new != old {
                change(&path, &new)?;
                changed = true;
            }
        }
    }
    let manual = |text: &str| text.replace(&format!("iface {name} inet dhcp"), &format!("iface {name} inet manual"));
    let on = |unit: &str| {
        ["multi-user.target.wants", "network-online.target.wants", "sockets.target.wants"]
            .iter()
            .any(|folder| fs::symlink_metadata(format!("/etc/systemd/system/{folder}/{unit}")).is_ok())
    };
    // `ifup` needs another program to ask for an address, and not every server has one.
    let client = ["dhclient", "udhcpc", "dhcpcd"].into_iter().any(has);
    let mut by_networkd = false;
    // The file may be left over from another time, when nothing reads it any more.
    let ifup = on("networking.service") && has("ifup");
    let interfaces = [vec!["/etc/network/interfaces".into()], files("/etc/network/interfaces.d", "")].concat();
    for path in interfaces.into_iter().filter(|_| ifup) {
        let old = read(&path);
        if let Some(new) = settings::interfaces(&old, name).filter(|_| !known || client) {
            let new = if client { new } else { manual(&new) };
            by_networkd |= !client;
            known = true;
            if new != old {
                change(&path, &new)?;
                changed = true;
            }
        }
    }
    if known && !by_networkd {
        return Ok(changed);
    }
    if on("NetworkManager.service") && !by_networkd {
        let text = format!(
            "[connection]\nid=touchdown\ntype=ethernet\ninterface-name={name}\nautoconnect-priority=999\n\n[ipv4]\nmethod=auto\n"
        );
        write("/etc/NetworkManager/system-connections/touchdown.nmconnection", text, 0o600)?;
        return Ok(true);
    }
    // The first file that fits a card is the one that counts.
    write(
        "/etc/systemd/network/00-00-touchdown.network",
        format!("[Match]\nName={name}\n\n[Network]\nDHCP=ipv4\n"),
        0o644,
    )?;
    run(&["systemctl", "enable", "--quiet", "systemd-networkd.service"])?;
    Ok(true)
}

/// Programs may be told to use the old address. It stays as one that the server has for itself.
fn old_address(facts: &Facts, changes: &mut Vec<String>) -> Result<()> {
    let Some(card) = &facts.card else {
        return Ok(());
    };
    for (at, address) in card.addresses.iter().enumerate() {
        let mut named = Vec::new();
        mentions(Path::new("/etc"), address, &mut named);
        // Those that wait on this address and on no other.
        let own: BTreeSet<u16> = facts
            .ports
            .iter()
            .filter(|port| !port.udp && port.address == *address)
            .filter(|port| {
                !facts.ports.iter().any(|other| {
                    !other.udp && other.port == port.port && ["0.0.0.0", "::"].contains(&other.address.as_str())
                })
            })
            .map(|port| port.port)
            .collect();
        if named.is_empty() && own.is_empty() {
            continue;
        }
        let unit = format!(
            "[Unit]\nDescription=Keeps the address that this server had before it moved\nDefaultDependencies=no\n\
             Wants=network-pre.target\nBefore=network-pre.target\n\n[Service]\nType=oneshot\nRemainAfterExit=yes\n\
             ExecStart=/bin/sh -c 'ip address replace {address}/32 dev lo'\n\n[Install]\nWantedBy=multi-user.target\n"
        );
        enable(&format!("touchdown-address-{at}.service"), &unit)?;
        let why = if named.is_empty() { String::new() } else { format!(", as it is named in {}", few(&named)) };
        changes.push(format!("the old address {address} stays as one of its own{why}"));
        if own.is_empty() {
            continue;
        }
        let ports: Vec<u16> = own.into_iter().collect();
        let nft = has("nft");
        if !nft && !has("iptables") {
            // The rehearsal says so too, as nobody gets there then.
            continue;
        }
        let rules = settings::redirect(&card.name, address, &ports, nft)?;
        let (path, with) = (format!("{OURS}/redirect-{at}"), if nft { "nft -f" } else { "sh -e" });
        write(&path, rules, 0o644)?;
        let unit = format!(
            "[Unit]\nDescription=Leads what comes to the new address to programs that wait on the old one\n\
             After=network-pre.target nftables.service ufw.service netfilter-persistent.service\n\n[Service]\n\
             Type=oneshot\nRemainAfterExit=yes\nExecStart=/bin/sh -c '{with} {path}'\n\n[Install]\nWantedBy=multi-user.target\n"
        );
        enable(&format!("touchdown-redirect-{at}.service"), &unit)?;
        let list: Vec<String> = ports.iter().map(u16::to_string).collect();
        changes.push(format!(
            "what comes to port {} is led to {address}, the only address its program uses",
            list.join(", ")
        ));
    }
    Ok(())
}

fn few(all: &[String]) -> String {
    match all.len() {
        0..=3 => all.join(", "),
        many => format!("{} and {} more places", all[..2].join(", "), many - 2),
    }
}

/// Finds the files that name an address, and in which line.
fn mentions(folder: &Path, address: &str, found: &mut Vec<String>) {
    // Those of the network are changed already, and the others do not count.
    let skipped =
        [OURS, "/etc/netplan", "/etc/network", "/etc/systemd/network", "/etc/ssl", "/etc/cloud", "/etc/NetworkManager"];
    let mut all: Vec<PathBuf> =
        fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
    all.sort();
    for path in all {
        let Ok(is) = fs::symlink_metadata(&path) else {
            continue;
        };
        if skipped.iter().any(|skipped| path == Path::new(skipped)) {
            continue;
        }
        if is.is_dir() {
            mentions(&path, address, found);
        } else if is.is_file() && is.size() < 1 << 20 {
            // What is no text is no setting.
            let text = fs::read_to_string(&path).unwrap_or_default();
            found.extend(settings::names(&text, address).first().map(|line| format!("{}:{line}", path.display())));
        }
    }
}

fn enable(name: &str, unit: &str) -> Result<()> {
    write(&format!("/etc/systemd/system/{name}"), unit, 0o644)?;
    run(&["systemctl", "enable", "--quiet", name]).map(drop)
}

/// Turns off what belongs to the place where the server was.
fn old_host(changes: &mut Vec<String>) -> Result<()> {
    if Path::new("/etc/cloud").is_dir() && !Path::new("/etc/cloud/cloud-init.disabled").exists() {
        // It would take the copy for a new server, and give that new keys and settings.
        write("/etc/cloud/cloud-init.disabled", "", 0o644)?;
        changes.push("cloud-init is off, as it would set the server up again as a new one".into());
    }
    let there = |unit: &&&str| {
        ["/etc", "/usr/lib", "/lib"].iter().any(|folder| Path::new(&format!("{folder}/systemd/system/{unit}")).exists())
    };
    // These three do nothing on another host by themselves.
    let quiet = ["qemu-guest-agent.service", "open-vm-tools.service", "hv-kvp-daemon.service"];
    for unit in OF_THE_OLD_HOST.iter().filter(there).filter(|unit| !unit.starts_with("cloud-") && !quiet.contains(unit))
    {
        run(&["systemctl", "disable", "--quiet", unit])?;
        changes.push(format!("{unit} is off, as it belongs to the old host"));
    }
    Ok(())
}

/// Virtax's disks need drivers that a server on other disks may have left out of its start-up image.
fn drivers(facts: &Facts, changes: &mut Vec<String>) -> Result<()> {
    let kernels: Vec<String> =
        files("/boot", "").into_iter().filter(|path| path.starts_with("/boot/vmlinuz-")).collect();
    let age = |path: &&String| fs::metadata(path).and_then(|is| is.modified()).ok();
    let newest = kernels.iter().max_by_key(age).and_then(|path| path.strip_prefix("/boot/vmlinuz-"));
    let wanted: BTreeSet<&str> = newest.into_iter().chain([facts.kernel.as_str()]).collect();
    for kernel in wanted {
        let config = read(&format!("/boot/config-{kernel}"));
        let built_in = |option: &str| config.lines().any(|line| line == format!("CONFIG_{option}=y"));
        let modules = format!("/lib/modules/{kernel}");
        // Nothing here can bring the driver, as the copy has no way out.
        ensure!(
            built_in("VIRTIO_NET") || !Path::new(&modules).exists() || holds(Path::new(&modules), "virtio_net.ko"),
            "the kernel {kernel} has no driver for Virtax's network card. On Ubuntu it is in linux-modules-extra-{kernel}: \
             install that on the old server"
        );
        let image = format!("/boot/initrd.img-{kernel}");
        if !Path::new(&image).exists() {
            continue;
        }
        let missing: Vec<&str> = [("VIRTIO_PCI", "virtio_pci"), ("VIRTIO_BLK", "virtio_blk")]
            .into_iter()
            .filter(|(option, _)| !built_in(option))
            .map(|(_, module)| module)
            .collect();
        if missing.is_empty() {
            continue;
        }
        let inside = run(&["lsinitramfs", &image])?;
        if missing.iter().all(|module| inside.contains(&format!("/{module}.ko"))) {
            continue;
        }
        write(
            "/etc/initramfs-tools/conf.d/touchdown",
            "# The drivers of the old host's disks are not enough here.\nMODULES=most\n",
            0o644,
        )?;
        run(&["update-initramfs", "-u", "-k", kernel])?;
        let inside = run(&["lsinitramfs", &image])?;
        ensure!(
            missing.iter().all(|module| inside.contains(&format!("/{module}.ko"))),
            "the start-up image of {kernel} still lacks the drivers of Virtax's disks after it was made again"
        );
        changes
            .push(format!("the start-up image of {kernel} was made again, as it lacked the drivers of Virtax's disks"));
    }
    Ok(())
}

/// Whether a folder has a file of this name somewhere, packed or not.
fn holds(folder: &Path, name: &str) -> bool {
    fs::read_dir(folder).into_iter().flatten().flatten().any(|entry| {
        let folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
        entry.file_name().to_string_lossy().starts_with(name) || folder && holds(&entry.path(), name)
    })
}

/// Our boot disk looks for this file, and goes on with it to the server's own boot menu.
fn boot(place: impl Fn(&str) -> Place, changes: &mut Vec<String>) -> Result<()> {
    let menu = ["/boot/grub", "/boot/grub2"].into_iter().find(|menu| Path::new(menu).join("grub.cfg").exists());
    let menu = menu.context("the copy has no boot menu of GRUB, and others are not supported yet")?;
    let path = format!("{menu}/grub.cfg");
    let (text, said) = settings::menu(&read(&path), place);
    if !said.is_empty() {
        change(&path, &text)?;
        changes.extend(said);
    }
    let alone = fs::metadata("/boot")?.dev() != fs::metadata("/")?.dev();
    let menu = if alone { menu.trim_start_matches("/boot") } else { menu };
    let text = format!(
        "# Touchdown's boot disk comes here, and goes on to this server's own boot menu.\n\
         set menu=($root){menu}\nif [ -s $menu/grubenv ]; then load_env --file $menu/grubenv; fi\nconfigfile $menu/grub.cfg\n"
    );
    write("/boot/touchdown.cfg", text, 0o644)
}

/// Has the copy look at itself when it has started, or has stopped in emergency mode, and say what it sees.
fn report(checks: &[String]) -> Result<()> {
    write(PROGRAM, fs::read("/proc/self/exe")?, 0o755)?;
    write(&format!("{OURS}/checks.json"), serde_json::to_vec(checks)?, 0o600)?;
    let unit = format!(
        "[Unit]\nDescription=Says over the serial port how this copy came up\nDefaultDependencies=no\n\n[Service]\n\
         ExecStart={PROGRAM} report {OURS}/checks.json\nStandardOutput=null\n\n[Install]\n\
         WantedBy=multi-user.target emergency.target rescue.target\n"
    );
    enable("touchdown-report.service", &unit)
}
