//! Atomic SFTP v3 replacement using the server's negotiated OpenSSH extension.
use super::{Packet, Sftp, string, wire_path};
use crate::{limits, remote::FileStamp, work::Cancellation};
use anyhow::{Context, Result, ensure};
use std::path::Path;

const RENAME: &[u8] = b"posix-rename@openssh.com";
const FSYNC: &[u8] = b"fsync@openssh.com";

#[derive(Clone, Copy, Default)]
pub(super) struct Extensions {
    pub rename: bool,
    fsync: bool,
}

impl Extensions {
    pub(super) fn read(packet: &mut Packet<'_>) -> Result<Self> {
        let mut caps = Self::default();
        while !packet.bytes.is_empty() {
            let name = packet.string()?;
            let version = packet.string()?;
            if version == b"1" {
                match name {
                    RENAME => caps.rename = true,
                    FSYNC => caps.fsync = true,
                    _ => {}
                }
            }
        }
        Ok(caps)
    }
}

pub(super) trait Wire {
    fn request(&mut self, kind: u8, body: &[u8]) -> Result<Vec<u8>>;
}
impl Wire for Sftp {
    fn request(&mut self, kind: u8, body: &[u8]) -> Result<Vec<u8>> {
        Sftp::request(self, kind, body)
    }
}

fn checked(response: &[u8]) -> Result<()> {
    ensure!(
        Packet::body(response, 101)?.u32()? == 0,
        "SFTP write was not acknowledged"
    );
    Ok(())
}

fn attrs(wire: &mut impl Wire, path: &Path) -> Result<FileStamp> {
    let response = wire.request(7, &string(&wire_path(path))?)?; // LSTAT preserves symbolic links.
    Packet::body(&response, 105)?.file_stamp()
}

fn matches(
    wire: &mut impl Wire,
    path: &Path,
    expected: &[u8],
    cancel: &Cancellation,
) -> Result<bool> {
    let mut open = string(&wire_path(path))?;
    open.extend(1u32.to_be_bytes());
    open.extend(0u32.to_be_bytes());
    let reply = wire.request(3, &open)?;
    let handle = string(Packet::body(&reply, 102)?.string()?)?;
    let result = (|| {
        let mut offset = 0usize;
        loop {
            cancel.check()?;
            let mut body = handle.clone();
            body.extend((offset as u64).to_be_bytes());
            body.extend(limits::REMOTE_TRANSFER_BYTES.to_be_bytes());
            let reply = wire.request(5, &body)?;
            if super::eof(&reply) {
                return Ok(offset == expected.len());
            }
            let data = Packet::body(&reply, 103)?.string()?;
            ensure!(!data.is_empty(), "Server returned an empty SFTP read");
            if !expected[offset..].starts_with(data) {
                return Ok(false);
            }
            offset += data.len();
        }
    })();
    let closed = wire.request(4, &handle);
    let result = result?;
    checked(&closed?)?;
    Ok(result)
}

pub(super) fn replace(
    wire: &mut impl Wire,
    caps: Extensions,
    path: &Path,
    stamp: &FileStamp,
    expected: &[u8],
    output: &[u8],
    cancel: &Cancellation,
) -> Result<FileStamp> {
    cancel.check()?;
    ensure!(
        caps.rename,
        "{}",
        crate::locale::tr("This SSH server cannot replace files atomically. Use Save a Copy.")
    );
    let current = attrs(wire, path)?;
    ensure!(
        current.mode & 0o170000 == 0o100000
            && current.mode & 0o7000 == 0
            && current.mode & 0o222 != 0,
        "Remote target is not a writable regular file with ordinary permissions"
    );
    let owner = current
        .owner
        .context("Server did not report file ownership")?;
    if current.size == Some(output.len() as u64) && matches(wire, path, output, cancel)? {
        // Includes an earlier successful publish whose reply was lost.
        ensure!(attrs(wire, path)? == current, crate::files::SaveConflict);
        return Ok(current);
    }
    ensure!(
        current == *stamp
            && current.size == Some(expected.len() as u64)
            && matches(wire, path, expected, cancel)?,
        crate::files::SaveConflict
    );
    let parent = path.parent().context("Remote file has no parent")?;
    let temporary = crate::remote::join_path(
        parent,
        Path::new(&format!(".superfile-{:032x}.tmp", fastrand::u128(..))),
    );
    let mut open = string(&wire_path(&temporary))?;
    open.extend(0x2au32.to_be_bytes()); // WRITE | CREAT | EXCL
    open.extend(4u32.to_be_bytes());
    open.extend(0o600u32.to_be_bytes());
    let reply = wire.request(3, &open)?;
    let handle = string(Packet::body(&reply, 102)?.string()?)?;
    let result = (|| {
        let staged = (|| {
            let mut offset = 0u64;
            for chunk in output.chunks(limits::REMOTE_TRANSFER_BYTES as usize) {
                cancel.check()?;
                let mut body = handle.clone();
                body.extend(offset.to_be_bytes());
                body.extend(string(chunk)?);
                checked(&wire.request(6, &body)?)?;
                offset += chunk.len() as u64;
            }
            // Copy ownership and permission bits before publishing. Refuse the
            // replacement if the server cannot preserve them.
            let mut attributes = handle.clone();
            attributes.extend(6u32.to_be_bytes());
            attributes.extend(owner.0.to_be_bytes());
            attributes.extend(owner.1.to_be_bytes());
            attributes.extend((current.mode & 0o777).to_be_bytes());
            checked(&wire.request(10, &attributes)?)?;
            if caps.fsync {
                let mut sync = string(FSYNC)?;
                sync.extend_from_slice(&handle);
                checked(&wire.request(200, &sync)?)?;
            }
            Ok::<_, anyhow::Error>(())
        })();
        let closed = wire.request(4, &handle);
        staged?;
        checked(&closed?)?;
        ensure!(
            attrs(wire, path)? == *stamp
                && matches(wire, path, expected, cancel)?
                && attrs(wire, path)? == *stamp,
            crate::files::SaveConflict
        );
        cancel.check()?;
        let mut rename = string(RENAME)?;
        rename.extend(string(&wire_path(&temporary))?);
        rename.extend(string(&wire_path(path))?);
        checked(&wire.request(200, &rename)?)?;
        let final_stamp = attrs(wire, path)?;
        ensure!(
            final_stamp.size == Some(output.len() as u64)
                && matches(wire, path, output, cancel)?
                && attrs(wire, path)? == final_stamp,
            crate::files::SaveConflict
        );
        Ok(final_stamp)
    })();
    if result.is_err() {
        // EXCL succeeded. Clean only the temp we created, never the destination.
        let _ = wire.request(13, &string(&wire_path(&temporary))?);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    struct Replies(VecDeque<(u8, Vec<u8>)>);
    impl Wire for Replies {
        fn request(&mut self, kind: u8, _: &[u8]) -> Result<Vec<u8>> {
            let (expected, response) = self.0.pop_front().expect("unexpected remote request");
            assert_eq!(expected, kind);
            Ok(response)
        }
    }
    fn response(kind: u8, data: impl AsRef<[u8]>) -> Vec<u8> {
        [vec![kind, 0, 0, 0, 0], data.as_ref().to_owned()].concat()
    }
    fn stamp(size: usize) -> FileStamp {
        FileStamp {
            size: Some(size as u64),
            modified: Some(123),
            mode: 0o100640,
            owner: Some((12, 34)),
        }
    }
    fn attributes(size: usize) -> Vec<u8> {
        let mut data = 15u32.to_be_bytes().to_vec();
        data.extend((size as u64).to_be_bytes());
        for v in [12u32, 34, 0o100640, 0, 123] {
            data.extend(v.to_be_bytes());
        }
        response(105, data)
    }
    fn reads(data: &[u8], eof: bool) -> Vec<(u8, Vec<u8>)> {
        let mut requests = vec![
            (3, response(102, string(b"r").unwrap())),
            (5, response(103, string(data).unwrap())),
        ];
        if eof {
            requests.push((5, response(101, 1u32.to_be_bytes())));
        }
        requests.push((4, response(101, 0u32.to_be_bytes())));
        requests
    }
    #[test]
    fn refuses_unsupported_server_and_same_stamp_different_bytes() {
        let mut wire = Replies(VecDeque::new());
        let path = Path::new("/notes");
        let cancel = Cancellation::default();
        assert!(
            replace(
                &mut wire,
                Extensions::default(),
                path,
                &stamp(3),
                b"old",
                b"next",
                &cancel
            )
            .is_err()
        );
        wire.0.push_back((7, attributes(3)));
        wire.0.extend(reads(b"bad", false));
        assert!(
            replace(
                &mut wire,
                Extensions {
                    rename: true,
                    fsync: false
                },
                path,
                &stamp(3),
                b"old",
                b"next",
                &cancel
            )
            .unwrap_err()
            .is::<crate::files::SaveConflict>()
        );
        assert!(wire.0.is_empty());
    }
    #[test]
    fn rechecks_after_upload_and_aborts_without_touching_destination() {
        let mut wire = Replies(VecDeque::from([(7, attributes(3))]));
        wire.0.extend(reads(b"old", true));
        wire.0.extend([
            (3, response(102, string(b"temp").unwrap())),
            (6, response(101, 0u32.to_be_bytes())),
            (10, response(101, 0u32.to_be_bytes())),
            (4, response(101, 0u32.to_be_bytes())),
            (7, attributes(4)),
            (13, response(101, 0u32.to_be_bytes())),
        ]);
        assert!(
            replace(
                &mut wire,
                Extensions {
                    rename: true,
                    fsync: false
                },
                Path::new("/notes"),
                &stamp(3),
                b"old",
                b"next",
                &Default::default()
            )
            .unwrap_err()
            .is::<crate::files::SaveConflict>()
        );
        assert!(wire.0.is_empty());
    }
    #[test]
    fn lost_publish_acknowledgement_is_resolved_without_rewriting() {
        let mut wire = Replies(VecDeque::from([(7, attributes(4))]));
        wire.0.extend(reads(b"next", true));
        wire.0.push_back((7, attributes(4)));
        assert_eq!(
            replace(
                &mut wire,
                Extensions {
                    rename: true,
                    fsync: false
                },
                Path::new("/notes"),
                &stamp(3),
                b"old",
                b"next",
                &Default::default()
            )
            .unwrap(),
            stamp(4)
        );
        assert!(wire.0.is_empty());
    }

    #[test]
    #[cfg(unix)]
    #[ignore = "native interoperability check requires SUPERFILE_TEST_SFTP_SERVER"]
    fn local_openssh_atomic_write_interoperability() -> Result<()> {
        use std::{
            fs,
            os::unix::{
                fs::{PermissionsExt, symlink},
                process::CommandExt,
            },
            process::Command,
        };
        let dir = tempfile::tempdir()?;
        let server = std::env::var_os("SUPERFILE_TEST_SFTP_SERVER")
            .context("Set the path of a native sftp-server")?;
        let mut command = Command::new(server);
        command.arg("-d").arg(dir.path()).process_group(0);
        let cancel = Cancellation::default();
        let mut client = Sftp::start(command, &cancel)?;
        ensure!(client.supports_replace());
        let path = dir.path().join("笔记.txt");
        fs::write(&path, b"old")?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640))?;
        let original = client.stat(&path, &cancel)?;
        let text = "new text 😀\r\n".repeat(15000);
        let saved = client.replace_text(&path, &original, b"old", text.as_bytes(), &cancel)?;
        assert_eq!(fs::read(&path)?, text.as_bytes());
        assert_eq!(saved.mode & 0o777, 0o640);
        // Reconcile the result even if a caller missed the previous acknowledgement.
        assert_eq!(
            client.replace_text(&path, &original, b"old", text.as_bytes(), &cancel)?,
            saved
        );
        fs::write(&path, vec![b'x'; text.len()])?;
        assert!(
            client
                .replace_text(&path, &saved, text.as_bytes(), b"blocked", &cancel)
                .is_err()
        );
        let link = dir.path().join("alias.txt");
        symlink(&path, &link)?;
        assert!(
            client
                .replace_text(&link, &saved, b"old", b"blocked", &cancel)
                .is_err()
        );
        assert_eq!(fs::read_dir(dir.path())?.count(), 2);
        assert!(fs::read(&path)?.iter().all(|b| *b == b'x'));
        Ok(())
    }
}
