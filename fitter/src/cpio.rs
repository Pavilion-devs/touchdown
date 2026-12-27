//! Writes the kind of archive that a kernel takes files from when it starts, before it has any disk.

/// Files by their paths, with their rights. The folders they are in come along by themselves.
pub fn archive(files: &[(String, u32, Vec<u8>)]) -> Vec<u8> {
    const FOLDER: u32 = 0o040_755;
    const FILE: u32 = 0o100_000;
    let mut out = Vec::new();
    let mut number = 0;
    let mut add = |path: &str, mode: u32, bytes: &[u8]| {
        number += 1;
        let fill = |out: &mut Vec<u8>| out.resize(out.len().next_multiple_of(4), 0);
        // The numbers of the file, its rights, its owner and group, its links, its time and its length, two devices, the
        // length of its name with the nought at the end, and a sum that nobody reads.
        let head = [number, mode, 0, 0, 1, 0, bytes.len() as u32, 0, 0, 0, 0, path.len() as u32 + 1, 0];
        out.extend(b"070701");
        for word in head {
            out.extend(format!("{word:08x}").bytes());
        }
        out.extend(path.bytes().chain([0]));
        fill(&mut out);
        out.extend(bytes);
        fill(&mut out);
    };
    let mut folders = Vec::new();
    for (path, mode, bytes) in files {
        for (at, _) in path.match_indices('/') {
            if !folders.contains(&&path[..at]) {
                add(&path[..at], FOLDER, &[]);
                folders.push(&path[..at]);
            }
        }
        add(path, FILE | mode, bytes);
    }
    add("TRAILER!!!", 0, &[]);
    out
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::process::{Command, Stdio};

    use super::*;

    #[test]
    fn others_can_read_the_archive() {
        let files = [("a/b/one".to_owned(), 0o755, b"hello".to_vec()), ("a/two".to_owned(), 0o600, vec![7; 4096])];
        let archive = archive(&files);
        assert_eq!(archive.len() % 4, 0);
        // The program of this name is on most machines that this is built on.
        let Ok(mut cpio) = Command::new("cpio").arg("-t").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn() else {
            return;
        };
        cpio.stdin.take().unwrap().write_all(&archive).unwrap();
        let listed = cpio.wait_with_output().unwrap();
        assert!(listed.status.success());
        assert_eq!(
            String::from_utf8(listed.stdout).unwrap().lines().collect::<Vec<_>>(),
            ["a", "a/b", "a/b/one", "a/two"]
        );
    }
}
