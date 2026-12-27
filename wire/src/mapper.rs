//! Disks that are put together out of parts of others, as LVM makes them, in the words of the kernel's device mapper.
//!
//! LVM has records of its own on the disk, and programs to read them, which a machine that prepares a copy does not have.
//! Nobody needs them for this: the kernel of the old server says which part of which partition each volume is, and the
//! copy has the same partitions. So the same volumes can be made there from what the old server said.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

/// A volume that lies on the partitions of one disk as it is, and only in pieces.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Volume {
    /// As the kernel calls it, such as `ubuntu--vg-ubuntu--lv`.
    pub name: String,
    pub uuid: String,
    pub pieces: Vec<Piece>,
    /// The paths under `/dev` that lead to it.
    pub paths: BTreeSet<String>,
}

/// All in sectors of 512 bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Piece {
    /// Where it begins in the volume.
    pub at: u64,
    pub length: u64,
    /// The number of the partition that has it, and where it begins there.
    pub partition: u32,
    pub from: u64,
}

#[cfg(target_os = "linux")]
pub use kernel::*;

#[cfg(target_os = "linux")]
mod kernel {
    use std::fs::{self, File};
    use std::io;
    use std::os::fd::AsRawFd;
    use std::path::{Path, PathBuf};
    use std::thread;
    use std::time::{Duration, Instant};

    use super::{BTreeSet, Piece, Volume};

    const DEV_CREATE: u32 = 3;
    const DEV_REMOVE: u32 = 4;
    const DEV_SUSPEND: u32 = 6;
    const TABLE_LOAD: u32 = 9;
    const TABLE_STATUS: u32 = 12;

    /// It asks for what the volume is made of, and not for how it is.
    const THE_TABLE: u32 = 1 << 4;
    const ANSWER_CUT_OFF: u32 = 1 << 8;
    /// Tells udev that this was meant, so that it makes the links to the volume and says that it is ready, now and when the
    /// system asks again later. LVM says the same.
    const MEANT: u32 = 0x40 << 16;

    /// `struct dm_ioctl`: how long it is, and where its parts begin.
    const HEAD: usize = 312;
    const COUNT: usize = 20;
    const FLAGS: usize = 28;
    const EVENT: usize = 32;
    const DEVICE: usize = 40;
    const NAME: usize = 48;
    const UUID: usize = 176;
    /// `struct dm_target_spec`, which comes before the words of each piece.
    const SPEC: usize = 40;

    fn number_at(bytes: &[u8], at: usize) -> u32 {
        u32::from_ne_bytes(bytes[at..at + 4].try_into().unwrap())
    }

    fn long_at(bytes: &[u8], at: usize) -> u64 {
        u64::from_ne_bytes(bytes[at..at + 8].try_into().unwrap())
    }

    fn text_at(bytes: &[u8], at: usize) -> String {
        let bytes = &bytes[at..];
        String::from_utf8_lossy(&bytes[..bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len())]).into_owned()
    }

    /// One question, or order, and the answer.
    struct Message(Vec<u8>);

    impl Message {
        fn new(room: usize) -> Self {
            let mut bytes = vec![0; HEAD + room];
            bytes[..4].copy_from_slice(&4u32.to_ne_bytes());
            bytes[12..16].copy_from_slice(&((HEAD + room) as u32).to_ne_bytes());
            bytes[16..20].copy_from_slice(&(HEAD as u32).to_ne_bytes());
            Self(bytes)
        }

        fn number(mut self, at: usize, number: u32) -> Self {
            self.0[at..at + 4].copy_from_slice(&number.to_ne_bytes());
            self
        }

        fn text(mut self, at: usize, text: &str) -> io::Result<Self> {
            // Both names have room for this many bytes, and one that ends them.
            if text.len() > 127 || text.contains('\0') {
                return Err(io::Error::other(format!("no volume can be called {text}")));
            }
            self.0[at..at + text.len()].copy_from_slice(text.as_bytes());
            Ok(self)
        }

        fn send(mut self, order: u32) -> io::Result<Vec<u8>> {
            let to = File::options().read(true).write(true).open("/dev/mapper/control")?;
            let request = 3 << 30 | (HEAD as u32) << 16 | 0xfd << 8 | order;
            // SAFETY: the kernel reads and writes as many bytes as the message says that it has.
            match unsafe { libc::ioctl(to.as_raw_fd(), request as _, self.0.as_mut_ptr()) } {
                -1 => Err(io::Error::last_os_error()),
                _ => Ok(self.0),
            }
        }
    }

    /// What a mapped disk is made of.
    pub struct Table {
        pub name: String,
        pub uuid: String,
        /// Where each part begins and how long it is, its kind, and the words about it.
        rows: Vec<(u64, u64, String, String)>,
        major_minor: (u32, u32),
    }

    impl Table {
        fn read(question: impl Fn(Message) -> io::Result<Message>) -> io::Result<Self> {
            let mut room = 16 << 10;
            let said = loop {
                let said = question(Message::new(room).number(FLAGS, THE_TABLE))?.send(TABLE_STATUS)?;
                if number_at(&said, FLAGS) & ANSWER_CUT_OFF == 0 {
                    break said;
                }
                room *= 4;
            };
            let (from, device) = (number_at(&said, 16) as usize, long_at(&said, DEVICE));
            let mut at = 0;
            let mut rows = Vec::new();
            for _ in 0..number_at(&said, COUNT) {
                let row = &said[from + at..];
                rows.push((long_at(row, 0), long_at(row, 8), text_at(&row[..SPEC], 24), text_at(row, SPEC)));
                at = number_at(row, 20) as usize;
            }
            let minor = (device & 0xff | device >> 12 & 0xf_ff00) as u32;
            let major_minor = ((device >> 8 & 0xfff) as u32, minor);
            Ok(Self { name: text_at(&said, NAME), uuid: text_at(&said, UUID), rows, major_minor })
        }

        fn called(name: &str) -> io::Result<Self> {
            Self::read(|message| message.text(NAME, name))
        }

        /// Of the disk with this number.
        pub fn of((major, minor): (u32, u32)) -> io::Result<Self> {
            let (major, minor) = (u64::from(major), u64::from(minor));
            let number = minor & 0xff | major << 8 | (minor & !0xff) << 12;
            Self::read(|mut message| {
                message.0[DEVICE..DEVICE + 8].copy_from_slice(&number.to_ne_bytes());
                Ok(message)
            })
        }

        /// The disk under it and the volume that it is there, or why it is not one that can be made again elsewhere.
        pub fn volume(&self) -> Result<(PathBuf, Volume), String> {
            let name = &self.name;
            if !self.uuid.starts_with("LVM-") {
                return Err(format!(
                    "{name} is encrypted, or mapped in another way than by LVM, and cannot be moved yet"
                ));
            }
            let (mut disk, mut pieces) = (None, Vec::new());
            for (at, length, kind, words) in &self.rows {
                let plain = words.split_once(' ').filter(|_| kind == "linear");
                let Some((on, from)) = plain.and_then(|(on, from)| Some((on, from.parse().ok()?))) else {
                    return Err(format!(
                        "{name} is a volume of LVM of the kind {kind}, and only plain ones can be moved"
                    ));
                };
                let part = fs::canonicalize(format!("/sys/dev/block/{on}")).map_err(|why| format!("{on}: {why}"))?;
                let number = fs::read_to_string(part.join("partition")).ok().and_then(|text| text.trim().parse().ok());
                let (Some(partition), Some(under)) = (number, part.parent()) else {
                    return Err(format!("{name} is on a disk without partitions, and cannot be moved yet"));
                };
                if disk.get_or_insert(under.to_owned()) != under {
                    return Err(format!("{name} is on more than one disk, and only one disk moves"));
                }
                pieces.push(Piece { at: *at, length: *length, partition, from });
            }
            let disk = disk.ok_or_else(|| format!("{name} has no place on a disk"))?;
            Ok((disk, Volume { name: name.clone(), uuid: self.uuid.clone(), pieces, paths: BTreeSet::new() }))
        }

        fn device(&self) -> io::Result<PathBuf> {
            let (major, minor) = self.major_minor;
            let at = fs::canonicalize(format!("/sys/dev/block/{major}:{minor}"))?;
            Ok(Path::new("/dev").join(at.file_name().unwrap_or_default()))
        }
    }

    /// The paths under `/dev` that lead to the volume, by which the server's settings may name it.
    pub fn paths(volume: &Volume) -> io::Result<BTreeSet<String>> {
        let device = Table::called(&volume.name)?.device()?;
        let mut found = BTreeSet::new();
        // The links to volumes are in a folder of `/dev` for each group of them, in `/dev/mapper`, and in the folders of
        // `/dev/disk`.
        for folder in fs::read_dir("/dev")?.chain(fs::read_dir("/dev/disk")?).flatten() {
            for link in fs::read_dir(folder.path()).into_iter().flatten().flatten() {
                if link.file_type().is_ok_and(|kind| kind.is_symlink())
                    && fs::canonicalize(link.path()).is_ok_and(|to| to == device)
                {
                    found.insert(link.path().display().to_string());
                }
            }
        }
        Ok(found)
    }

    /// What the volume is made of, as the kernel reads it: a head for each piece, and then the words about it.
    fn table(volume: &Volume, partition: impl Fn(u32) -> Option<PathBuf>) -> io::Result<Vec<u8>> {
        let mut table = Vec::new();
        for piece in &volume.pieces {
            let on = partition(piece.partition)
                .ok_or_else(|| io::Error::other(format!("{} needs partition {}", volume.name, piece.partition)))?;
            let words = format!("{} {}\0", on.display(), piece.from);
            let length = (SPEC + words.len()).next_multiple_of(8);
            let begins = table.len();
            table.extend(piece.at.to_ne_bytes());
            table.extend(piece.length.to_ne_bytes());
            table.extend(0u32.to_ne_bytes());
            table.extend((length as u32).to_ne_bytes());
            table.extend(b"linear\0\0\0\0\0\0\0\0\0\0");
            table.extend(words.bytes());
            table.resize(begins + length, 0);
        }
        Ok(table)
    }

    /// Makes the volume out of these partitions, and answers its device. If the system was faster it is taken as it is.
    pub fn make(volume: &Volume, partition: impl Fn(u32) -> Option<PathBuf>) -> io::Result<PathBuf> {
        let table = table(volume, &partition)?;
        let named = |room| Message::new(room).text(NAME, &volume.name);
        let ours = match named(0)?.text(UUID, &volume.uuid)?.send(DEV_CREATE) {
            Ok(_) => true,
            Err(why) if why.raw_os_error() == Some(libc::EBUSY) => false,
            Err(why) => return Err(why),
        };
        let made = (|| {
            if ours {
                let mut load = named(table.len())?.number(COUNT, volume.pieces.len() as u32);
                load.0[HEAD..].copy_from_slice(&table);
                load.send(TABLE_LOAD)?;
                // Without the flag to stop it, this has it begin.
                named(0)?.number(EVENT, MEANT).send(DEV_SUSPEND)?;
            }
            ready(volume, &partition)
        })();
        if ours && made.is_err() {
            let _ = remove(volume);
        }
        made
    }

    /// Waits until the volume is there. Another disk may have one of the same name, and that is refused.
    fn ready(volume: &Volume, partition: impl Fn(u32) -> Option<PathBuf>) -> io::Result<PathBuf> {
        let on = volume.pieces.first().and_then(|piece| partition(piece.partition));
        let part = on.and_then(|on| fs::canonicalize(Path::new("/sys/class/block").join(on.file_name()?)).ok());
        let disk = part.as_deref().and_then(Path::parent);
        let began = Instant::now();
        loop {
            let now = Table::called(&volume.name)?;
            let device = now.device()?;
            if !now.rows.is_empty() && device.exists() {
                let is_it = |(on, now): (PathBuf, Volume)| Some(&*on) == disk && now.pieces == volume.pieces;
                if now.uuid == volume.uuid && now.volume().is_ok_and(is_it) {
                    return Ok(device);
                }
                return Err(io::Error::other(format!("there is another volume called {}", volume.name)));
            }
            if began.elapsed() > Duration::from_secs(5) {
                return Err(io::Error::other(format!("{} does not come", volume.name)));
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Takes the volume away, and with it the hold on its partitions. What is on them stays.
    pub fn remove(volume: &Volume) -> io::Result<()> {
        let began = Instant::now();
        loop {
            match Message::new(0).text(NAME, &volume.name)?.send(DEV_REMOVE) {
                // Somebody looks at it, as udev does with a disk that is new.
                Err(why) if why.raw_os_error() == Some(libc::EBUSY) && began.elapsed() < Duration::from_secs(5) => {
                    thread::sleep(Duration::from_millis(20));
                }
                Err(why) if why.raw_os_error() == Some(libc::ENXIO) => return Ok(()),
                done => return done.map(drop),
            }
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_volume_in_two_pieces_is_written_as_the_kernel_reads_it() {
            let piece = |at, length, from| Piece { at, length, partition: 3, from };
            let volume = Volume { pieces: vec![piece(0, 2048, 2048), piece(2048, 1024, 8192)], ..Volume::default() };
            let bytes = table(&volume, |number| Some(format!("/dev/vda{number}").into())).unwrap();
            let row = |at| {
                (long_at(&bytes, at), long_at(&bytes, at + 8), text_at(&bytes, at + 24), text_at(&bytes, at + SPEC))
            };
            assert_eq!(row(0), (0, 2048, "linear".into(), "/dev/vda3 2048".into()));
            let next = number_at(&bytes, 20) as usize;
            assert_eq!(row(next), (2048, 1024, "linear".into(), "/dev/vda3 8192".into()));
            assert_eq!(next + number_at(&bytes, next + 20) as usize, bytes.len());
            assert!(table(&volume, |_| None).is_err());
        }
    }
}
