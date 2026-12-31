//! As much of PostgreSQL's language as it takes to ask the one on this server a question, by its own socket and as its own
//! user. No setting of it has to change for that, and no password is needed.

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A cluster that runs here, as Debian and Ubuntu set them up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cluster {
    /// Such as `15-main`.
    pub name: String,
    pub data: PathBuf,
    /// Where its programs come to it.
    pub socket: PathBuf,
    /// Whose it is. The first user of the database has the same name.
    pub user: (String, u32, u32),
}

impl Cluster {
    /// Reads what a cluster wrote down when it started, in `postmaster.pid` in its folder.
    fn at(name: &str, data: PathBuf) -> io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let written = std::fs::read_to_string(data.join("postmaster.pid"))?;
        let lines: Vec<&str> = written.lines().map(str::trim).collect();
        let (Some(port), Some(folder)) = (lines.get(3), lines.get(4).filter(|folder| !folder.is_empty())) else {
            return Err(crate::bad(format!("{name} did not write down where it can be asked")));
        };
        let of = std::fs::metadata(&data)?;
        let users = std::fs::read_to_string("/etc/passwd")?;
        let by_number = |line: &&str| line.split(':').nth(2) == Some(of.uid().to_string().as_str());
        let user = users.lines().find(by_number).and_then(|line| line.split(':').next()).unwrap_or("postgres");
        Ok(Self {
            name: name.to_owned(),
            socket: Path::new(folder).join(format!(".s.PGSQL.{port}")),
            user: (user.to_owned(), of.uid(), of.gid()),
            data,
        })
    }

    /// All that run here.
    pub fn all() -> io::Result<Vec<Self>> {
        let mut all = Vec::new();
        for file in std::fs::read_dir("/run/postgresql").into_iter().flatten().flatten() {
            let file = file.file_name().into_string().unwrap_or_default();
            // `15-main.pid`, with the number of its process.
            let Some(name) = file.strip_suffix(".pid").filter(|name| name.contains('-')) else {
                continue;
            };
            let id = std::fs::read_to_string(Path::new("/run/postgresql").join(&file))?;
            let Ok(data) = std::fs::read_link(format!("/proc/{}/cwd", id.trim())) else {
                continue; // it is gone, and left that behind
            };
            all.push(Self::at(name, data)?);
        }
        Ok(all)
    }

    /// Comes to its socket as its own user, by which it knows who that is.
    #[cfg(target_os = "linux")]
    pub fn call(&self) -> io::Result<UnixStream> {
        let (socket, (_, user, group)) = (self.socket.clone(), self.user.clone());
        let called = std::thread::spawn(move || {
            // The kernel keeps who somebody is for each thread, and only the C library changes it for all. This one ends here.
            // SAFETY: two system calls with plain numbers.
            let changed = unsafe {
                libc::syscall(libc::SYS_setresgid, group, group, group) == 0
                    && libc::syscall(libc::SYS_setresuid, user, user, user) == 0
            };
            if changed { UnixStream::connect(socket) } else { Err(io::Error::last_os_error()) }
        });
        called.join().map_err(|_| io::Error::other("the call to PostgreSQL fell over"))?
    }

    #[cfg(target_os = "linux")]
    pub fn session(&self) -> io::Result<Session> {
        Session::open(self.call()?, &self.user.0)
    }
}

/// Somebody who asks one question after the other.
pub struct Session {
    stream: UnixStream,
}

impl Session {
    pub fn open(stream: UnixStream, user: &str) -> io::Result<Self> {
        // It may stand still, as when its disk is full, and nobody is to wait for that.
        stream.set_read_timeout(Some(Duration::from_secs(20)))?;
        stream.set_write_timeout(Some(Duration::from_secs(20)))?;
        let mut session = Self { stream };
        let mut hello = 196_608_i32.to_be_bytes().to_vec(); // version 3.0
        for word in ["user", user, "database", "postgres", "application_name", "touchdown"] {
            hello.extend_from_slice(word.as_bytes());
            hello.push(0);
        }
        hello.push(0);
        session.stream.write_all(&(hello.len() as i32 + 4).to_be_bytes())?;
        session.stream.write_all(&hello)?;
        session.answer()?;
        Ok(session)
    }

    /// Asks something in SQL, and answers the rows, each value as text. Nothing is an empty text here.
    pub fn ask(&mut self, question: &str) -> io::Result<Vec<Vec<String>>> {
        let mut message = vec![b'Q'];
        message.extend_from_slice(&(question.len() as i32 + 5).to_be_bytes());
        message.extend_from_slice(question.as_bytes());
        message.push(0);
        // When it has ended, what it said last is worth more than that nobody listens.
        let asked = self.stream.write_all(&message);
        let answer = self.answer();
        if answer.as_ref().is_err_and(|why| why.kind() != io::ErrorKind::InvalidData) {
            asked.and(answer)
        } else {
            answer
        }
    }

    /// The first value of the first row.
    pub fn one(&mut self, question: &str) -> io::Result<String> {
        let first = self.ask(question)?.into_iter().next().and_then(|row| row.into_iter().next());
        first.ok_or_else(|| crate::bad(format!("PostgreSQL answered nothing to: {question}")))
    }

    /// What it says until it is ready for the next question.
    fn answer(&mut self) -> io::Result<Vec<Vec<String>>> {
        let (mut rows, mut wrong) = (Vec::new(), None);
        loop {
            let mut head = [0; 5];
            if let Err(why) = self.stream.read_exact(&mut head) {
                return Err(wrong.unwrap_or(why));
            }
            let length = i32::from_be_bytes(head[1..].try_into().unwrap());
            let length = usize::try_from(length - 4).ok().filter(|length| *length < 1 << 24);
            let mut bytes = vec![0; length.ok_or_else(|| crate::bad("this is not PostgreSQL"))?];
            self.stream.read_exact(&mut bytes)?;
            match head[0] {
                b'Z' => return wrong.map_or(Ok(rows), Err),
                b'D' => rows.push(row(&bytes).ok_or_else(|| crate::bad("a row that ends early"))?),
                b'E' => {
                    let text = |kind: u8| {
                        let mut parts = bytes.split(|byte| *byte == 0);
                        parts.find(|part| part.first() == Some(&kind)).map(|part| String::from_utf8_lossy(&part[1..]))
                    };
                    wrong = Some(crate::bad(format!("PostgreSQL: {}", text(b'M').unwrap_or_default())));
                }
                // Anything but that this user needs no password.
                b'R' if bytes.first_chunk() != Some(&[0; 4]) => {
                    return Err(crate::bad("PostgreSQL asks its own user for a password"));
                }
                _ => {}
            }
        }
    }
}

fn row(bytes: &[u8]) -> Option<Vec<String>> {
    let (count, mut rest) = bytes.split_first_chunk::<2>()?;
    let mut row = Vec::new();
    for _ in 0..u16::from_be_bytes(*count) {
        let (length, after) = rest.split_first_chunk::<4>()?;
        // There is no value when this is less than nought.
        let length = usize::try_from(i32::from_be_bytes(*length)).unwrap_or(0);
        row.push(String::from_utf8_lossy(after.get(..length)?).into_owned());
        rest = &after[length..];
    }
    Some(row)
}

/// A place in PostgreSQL's log as a number, from how it writes it: `16/B374D848`.
pub fn place(text: &str) -> Option<u64> {
    let (high, low) = text.trim().split_once('/')?;
    Some(u64::from(u32::from_str_radix(high, 16).ok()?) << 32 | u64::from(u32::from_str_radix(low, 16).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_read() {
        assert_eq!(place("0/0"), Some(0));
        assert_eq!(place("16/B374D848"), Some(0x16_B374_D848));
        assert!(place("1/00000002") > place("0/FFFFFFFF"));
        for wrong in ["", "16", "x/1", "1/1FFFFFFFF"] {
            assert_eq!(place(wrong), None, "{wrong}");
        }
    }

    /// Says what PostgreSQL would.
    fn said(kind: u8, bytes: &[u8]) -> Vec<u8> {
        [&[kind], &(bytes.len() as i32 + 4).to_be_bytes()[..], bytes].concat()
    }

    #[test]
    fn answers_are_read_and_so_is_what_went_wrong() {
        let (here, mut there) = UnixStream::pair().unwrap();
        let ready = said(b'Z', b"I");
        let two = said(b'D', &[&[0, 2, 0, 0, 0, 3][..], b"0/7", &[0xff; 4]].concat());
        let all = [said(b'R', &[0; 4]), said(b'S', b"a\0b\0"), ready.clone(), said(b'T', b"\0\0"), two, ready.clone()];
        there.write_all(&all.concat()).unwrap();
        let mut session = Session::open(here, "postgres").unwrap();
        assert_eq!(session.ask("select").unwrap(), [["0/7", ""]]);
        there.write_all(&[said(b'E', b"SERROR\0Mno such thing\0\0"), ready].concat()).unwrap();
        assert!(session.one("select").unwrap_err().to_string().contains("no such thing"));
        // It ends the session, as when it is shut down.
        there.write_all(&said(b'E', b"SFATAL\0Mit is being shut down\0\0")).unwrap();
        drop(there);
        assert!(session.ask("select").unwrap_err().to_string().contains("shut down"));
    }

    #[test]
    fn a_password_is_not_made_up() {
        let (here, mut there) = UnixStream::pair().unwrap();
        there.write_all(&said(b'R', &[0, 0, 0, 10])).unwrap();
        assert!(Session::open(here, "postgres").is_err());
    }
}
