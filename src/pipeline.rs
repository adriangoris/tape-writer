//! Builds the write, verify, restore and scan scripts (SPEC §6.1, §6.2)
//! exactly as they are shown in the Command panel and run as jobs.
//!
//! Scripts print marker lines the app reads back:
//! `[tape-file N]` (the session's tape file number), `[phase …]` (shown in
//! the jobs bar).

use std::path::{Path, PathBuf};

use crate::drive::shell_quote;
use crate::settings::{Cipher, Encryption, Settings};

/// One queued source (file or folder) for a write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteSource {
    pub path: PathBuf,
}

impl WriteSource {
    /// `-C <parent> <name>`: members are stored relative to the parent, so a
    /// restore recreates `Projects_2026/…` under the destination.
    fn tar_args(&self) -> String {
        let parent = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("/"));
        let name = self
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| ".".into());
        format!(
            "-C {} {}",
            shell_quote(&parent.to_string_lossy()),
            shell_quote(&name)
        )
    }
}

/// Where secrets come from, when encrypting or decrypting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Secret {
    /// Key file (age identity, stenc key) or passphrase file (GPG, OpenSSL).
    pub file: PathBuf,
    /// The file is a temporary copy of a typed passphrase: delete it when
    /// the job exits.
    pub temporary: bool,
}

/// Everything a write script needs.
pub struct WritePlan<'a> {
    pub device: &'a str,
    pub settings: &'a Settings,
    pub sources: &'a [WriteSource],
    /// Catalogue folder for this tape (`--index-file` goes here).
    pub catalogue_dir: &'a Path,
    pub compression: bool,
    pub secret: Option<&'a Secret>,
}

const FILE_NUMBER: &str = r"sed -n 's/^File number=\([0-9]*\),.*/\1/p'";

pub fn write_script(p: &WritePlan) -> String {
    let dev = shell_quote(p.device);
    let s = p.settings;
    let enc = s.encryption();
    // Hardware compression is useless on encrypted streams (SPEC §6.1).
    let compression = p.compression && !matches!(enc, Some(Encryption::Tar(_)));
    let cat = shell_quote(&p.catalogue_dir.to_string_lossy());

    let mut out = vec!["set -e".to_string()];
    out.extend(secret_cleanup(p.secret));
    out.push(format!("mkdir -p {cat}"));
    out.push(format!(
        "mt -f {dev} compression {}",
        if compression { 1 } else { 0 }
    ));
    if let (Some(Encryption::Drive), Some(secret)) = (enc, p.secret) {
        out.push(format!(
            "stenc -f {dev} -e on -k {} -a 1",
            shell_quote(&secret.file.to_string_lossy())
        ));
    }
    out.push(format!("mt -f {dev} eod  # always append, never overwrite"));
    out.push(format!(
        "file=$(( $(mt -f {dev} status | {FILE_NUMBER}) + 1 ))"
    ));
    out.push("echo \"[tape-file $file]\"".into());
    out.push("echo '[phase Writing]'".into());

    let mut cmd = format!(
        "tar -c -vv -f - -b {} --index-file={cat}/file-$file.txt",
        s.tar_blocking()
    );
    for src in p.sources {
        cmd.push_str(" \\\n    ");
        cmd.push_str(&src.tar_args());
    }
    if let (Some(Encryption::Tar(c)), Some(secret)) = (enc, p.secret) {
        cmd.push_str(" \\\n  | ");
        cmd.push_str(&encrypt_cmd(c, secret));
    }
    if s.buffer_gib > 0 {
        cmd.push_str(" \\\n  | ");
        cmd.push_str(&mbuffer_cmd(s, s.buffer_gib, true));
    }
    cmd.push_str(&format!(
        " \\\n  | dd of={dev} bs={} iflag=fullblock status=progress",
        s.block_arg()
    ));
    out.push(cmd);

    if s.verify {
        out.push("echo '[phase Verifying]'".into());
        out.push(format!("mt -f {dev} asf $((file - 1))"));
        out.push(read_pipeline(
            &dev,
            s,
            enc,
            p.secret,
            0,
            &format!("tar -t -f - -b {} > /dev/null", s.tar_blocking()),
        ));
        out.push(format!("mt -f {dev} eod"));
    }
    if enc == Some(Encryption::Drive) {
        out.push(format!("stenc -f {dev} -e off"));
    }
    out.push("echo '[phase Done]'".into());
    out.join("\n")
}

/// One tape file to restore from, with the members to extract (empty =
/// the whole session).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestorePart {
    pub file: u32,
    pub members: Vec<String>,
    pub encryption: Option<Encryption>,
    pub block_size_kib: u32,
}

pub fn restore_script(
    device: &str,
    settings: &Settings,
    parts: &[RestorePart],
    destination: &Path,
    secret: Option<&Secret>,
) -> String {
    let dev = shell_quote(device);
    let dest = shell_quote(&destination.to_string_lossy());
    let mut out = vec!["set -e".to_string()];
    out.extend(secret_cleanup(secret));
    out.push(format!("mkdir -p {dest}"));
    let mut sorted: Vec<&RestorePart> = parts.iter().collect();
    sorted.sort_by_key(|p| p.file);
    for part in sorted {
        // Each session is read with the block size it was written with.
        let s = Settings {
            block_size_kib: part.block_size_kib,
            ..settings.clone()
        };
        if part.encryption == Some(Encryption::Drive)
            && let Some(secret) = secret
        {
            out.push(format!(
                "stenc -f {dev} -d on -k {}",
                shell_quote(&secret.file.to_string_lossy())
            ));
        }
        out.push(format!("echo '[phase Restoring tape file {}]'", part.file));
        out.push(format!("mt -f {dev} asf {}", part.file - 1));
        let mut tar = format!("tar -x -v -f - -b {} -C {dest}", s.tar_blocking());
        for m in &part.members {
            tar.push_str(" \\\n    ");
            tar.push_str(&shell_quote(m));
        }
        out.push(read_pipeline(
            &dev,
            &s,
            part.encryption,
            secret,
            settings.restore_buffer_gib,
            &tar,
        ));
    }
    out.push("echo '[phase Done]'".into());
    out.join("\n")
}

/// List a session that has no catalogue by reading it (SPEC §6: Scan).
pub fn scan_script(
    device: &str,
    settings: &Settings,
    file: u32,
    catalogue_dir: &Path,
    encryption: Option<Encryption>,
    secret: Option<&Secret>,
) -> String {
    let dev = shell_quote(device);
    let cat = shell_quote(&catalogue_dir.to_string_lossy());
    let mut out = vec!["set -e".to_string()];
    out.extend(secret_cleanup(secret));
    out.push(format!("mkdir -p {cat}"));
    out.push(format!("echo '[phase Scanning tape file {file}]'"));
    out.push(format!("mt -f {dev} asf {}", file - 1));
    out.push(read_pipeline(
        &dev,
        settings,
        encryption,
        secret,
        0,
        &format!(
            "tar -t -vv -f - -b {} > {cat}/file-{file}.txt",
            settings.tar_blocking()
        ),
    ));
    out.join("\n")
}

/// `dd if=$DEV … [| mbuffer] [| decrypt] | <consumer>`
fn read_pipeline(
    dev: &str,
    s: &Settings,
    enc: Option<Encryption>,
    secret: Option<&Secret>,
    buffer_gib: u32,
    consumer: &str,
) -> String {
    let mut cmd = format!(
        "dd if={dev} bs={} iflag=fullblock status=progress",
        s.block_arg()
    );
    if buffer_gib > 0 {
        cmd.push_str(" \\\n  | ");
        cmd.push_str(&mbuffer_cmd(s, buffer_gib, false));
    }
    if let (Some(Encryption::Tar(c)), Some(secret)) = (enc, secret) {
        cmd.push_str(" \\\n  | ");
        cmd.push_str(&decrypt_cmd(c, secret));
    }
    cmd.push_str(" \\\n  | ");
    cmd.push_str(consumer);
    cmd
}

fn mbuffer_cmd(s: &Settings, gib: u32, writing: bool) -> String {
    let mut cmd = format!("mbuffer -s {} -m {gib}G", s.block_arg());
    if writing {
        cmd.push_str(&format!(" -P {}", s.start_pct));
        if s.refill_pct > 0 {
            cmd.push_str(&format!(" -p {}", s.refill_pct));
        }
        if s.lock_buffer {
            cmd.push_str(" -L");
        }
    }
    cmd
}

fn encrypt_cmd(c: Cipher, secret: &Secret) -> String {
    let f = shell_quote(&secret.file.to_string_lossy());
    match c {
        Cipher::Age => format!("age -e -i {f}"),
        Cipher::Gpg => format!(
            "gpg --batch --pinentry-mode loopback --passphrase-file {f} --symmetric --cipher-algo AES256 -o -"
        ),
        Cipher::OpenSsl => format!("openssl enc -aes-256-cbc -salt -pbkdf2 -pass file:{f}"),
    }
}

fn decrypt_cmd(c: Cipher, secret: &Secret) -> String {
    let f = shell_quote(&secret.file.to_string_lossy());
    match c {
        Cipher::Age => format!("age -d -i {f}"),
        Cipher::Gpg => format!(
            "gpg --batch --pinentry-mode loopback --passphrase-file {f} --decrypt -o -"
        ),
        Cipher::OpenSsl => format!("openssl enc -d -aes-256-cbc -pbkdf2 -pass file:{f}"),
    }
}

/// Delete a typed passphrase's temporary file however the job ends.
fn secret_cleanup(secret: Option<&Secret>) -> Option<String> {
    let s = secret.filter(|s| s.temporary)?;
    Some(format!(
        "trap 'rm -f {}' EXIT",
        shell_quote(&s.file.to_string_lossy()).replace('\'', r"'\''")
    ))
}

/// Parse `[tape-file N]`.
pub fn tape_file_marker(line: &str) -> Option<u32> {
    line.trim()
        .strip_prefix("[tape-file ")?
        .strip_suffix(']')?
        .parse()
        .ok()
}

/// Parse `[phase Writing]`.
pub fn phase_marker(line: &str) -> Option<&str> {
    line.trim().strip_prefix("[phase ")?.strip_suffix(']')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Method;

    fn plan_script(s: &Settings, secret: Option<&Secret>) -> String {
        let sources = [
            WriteSource { path: "/mnt/nas-archive/2026/Projects_2026".into() },
            WriteSource { path: "/mnt/nas-archive/2026/render final.mov".into() },
        ];
        write_script(&WritePlan {
            device: "/dev/nst0",
            settings: s,
            sources: &sources,
            catalogue_dir: Path::new("/home/u/.local/share/tape-writer/EU15VFYJFL"),
            compression: true,
            secret,
        })
    }

    #[test]
    fn default_write_matches_the_original_command() {
        let script = plan_script(&Settings::default(), None);
        assert_eq!(
            script,
            r#"set -e
mkdir -p /home/u/.local/share/tape-writer/EU15VFYJFL
mt -f /dev/nst0 compression 1
mt -f /dev/nst0 eod  # always append, never overwrite
file=$(( $(mt -f /dev/nst0 status | sed -n 's/^File number=\([0-9]*\),.*/\1/p') + 1 ))
echo "[tape-file $file]"
echo '[phase Writing]'
tar -c -vv -f - -b 2048 --index-file=/home/u/.local/share/tape-writer/EU15VFYJFL/file-$file.txt \
    -C /mnt/nas-archive/2026 Projects_2026 \
    -C /mnt/nas-archive/2026 'render final.mov' \
  | mbuffer -s 1M -m 16G -P 80 \
  | dd of=/dev/nst0 bs=1M iflag=fullblock status=progress
echo '[phase Done]'"#
        );
    }

    #[test]
    fn buffer_off_verify_and_gpg() {
        let s = Settings {
            buffer_gib: 0,
            verify: true,
            encrypt: true,
            method: Method::Tar,
            cipher: Cipher::Gpg,
            block_size_kib: 256,
            ..Settings::default()
        };
        let secret = Secret { file: "/run/user/1000/tape-writer/pass-1".into(), temporary: true };
        let script = plan_script(&s, Some(&secret));
        assert!(script.contains("trap 'rm -f /run/user/1000/tape-writer/pass-1' EXIT"));
        // Encrypted data doesn't compress.
        assert!(script.contains("compression 0"));
        assert!(!script.contains("mbuffer"));
        assert!(script.contains("| gpg --batch --pinentry-mode loopback --passphrase-file /run/user/1000/tape-writer/pass-1 --symmetric"));
        assert!(script.contains("| dd of=/dev/nst0 bs=256k iflag=fullblock status=progress"));
        assert!(script.contains("mt -f /dev/nst0 asf $((file - 1))\ndd if=/dev/nst0 bs=256k"));
        assert!(script.contains("--decrypt -o - \\\n  | tar -t -f - -b 512 > /dev/null"));
        // The passphrase itself never appears.
        assert!(!script.contains("TAPE_PASS"));
    }

    #[test]
    fn drive_encryption_turns_stenc_on_and_off() {
        let s = Settings { encrypt: true, method: Method::Drive, ..Settings::default() };
        let key = Secret { file: "/home/u/tape.key".into(), temporary: false };
        let script = plan_script(&s, Some(&key));
        assert!(script.contains("stenc -f /dev/nst0 -e on -k /home/u/tape.key -a 1"));
        assert!(script.ends_with("stenc -f /dev/nst0 -e off\necho '[phase Done]'"));
        assert!(script.contains("compression 1"));
        assert!(!script.contains("trap"));
    }

    #[test]
    fn restore_in_tape_order_with_members() {
        let s = Settings { restore_buffer_gib: 4, ..Settings::default() };
        let parts = [
            RestorePart {
                file: 3,
                members: vec!["Camera/a b.mov".into()],
                encryption: None,
                block_size_kib: 1024,
            },
            RestorePart { file: 1, members: vec![], encryption: None, block_size_kib: 256 },
        ];
        let script = restore_script("/dev/nst0", &s, &parts, Path::new("/home/u/Restore"), None);
        assert_eq!(
            script,
            r#"set -e
mkdir -p /home/u/Restore
echo '[phase Restoring tape file 1]'
mt -f /dev/nst0 asf 0
dd if=/dev/nst0 bs=256k iflag=fullblock status=progress \
  | mbuffer -s 256k -m 4G \
  | tar -x -v -f - -b 512 -C /home/u/Restore
echo '[phase Restoring tape file 3]'
mt -f /dev/nst0 asf 2
dd if=/dev/nst0 bs=1M iflag=fullblock status=progress \
  | mbuffer -s 1M -m 4G \
  | tar -x -v -f - -b 2048 -C /home/u/Restore \
    'Camera/a b.mov'
echo '[phase Done]'"#
        );
    }

    #[test]
    fn scan_writes_the_index() {
        let script = scan_script(
            "/dev/nst0",
            &Settings::default(),
            2,
            Path::new("/cat"),
            None,
            None,
        );
        assert!(script.contains("mt -f /dev/nst0 asf 1\n"));
        assert!(script.ends_with("| tar -t -vv -f - -b 2048 > /cat/file-2.txt"));
    }

    #[test]
    fn markers() {
        assert_eq!(tape_file_marker("[tape-file 3]"), Some(3));
        assert_eq!(tape_file_marker("$ echo \"[tape-file $file]\""), None);
        assert_eq!(phase_marker("[phase Verifying]"), Some("Verifying"));
    }

    /// Runs the real write and restore scripts against a file standing in
    /// for the tape, with fake `mt`, and checks the round trip.
    #[test]
    fn round_trip_through_a_fake_tape() {
        use std::process::Command;
        let root = std::env::temp_dir().join(format!("tw-pipe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let src = root.join("src/My Folder");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("sub/a.txt"), "hello tape").unwrap();
        std::fs::write(root.join("src/single file.bin"), vec![7u8; 300_000]).unwrap();
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        // A fake mt: status says file 0; everything else succeeds.
        std::fs::write(
            bin.join("mt"),
            "#!/bin/sh\ncase \"$3\" in status) echo 'File number=0, block number=0, partition=0.';; esac\nexit 0\n",
        )
        .unwrap();
        Command::new("chmod").arg("+x").arg(bin.join("mt")).status().unwrap();

        let tape = root.join("tape.img");
        let tape_s = tape.to_string_lossy().into_owned();
        let cat = root.join("cat");
        let s = Settings { buffer_gib: 0, block_size_kib: 64, ..Settings::default() };
        let sources = [
            WriteSource { path: src.clone() },
            WriteSource { path: root.join("src/single file.bin") },
        ];
        let script = write_script(&WritePlan {
            device: &tape_s,
            settings: &s,
            sources: &sources,
            catalogue_dir: &cat,
            compression: true,
            secret: None,
        });
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        let run = |script: &str| {
            Command::new("bash")
                .args(["-o", "pipefail", "-c", script])
                .env("PATH", &path)
                .output()
                .unwrap()
        };
        let out = run(&script);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert!(stdout.lines().any(|l| tape_file_marker(l) == Some(1)));

        let idx = std::fs::read_to_string(cat.join("file-1.txt")).unwrap();
        assert!(idx.contains("My Folder/sub/a.txt"));
        assert!(idx.contains("single file.bin"));

        let dest = root.join("restore");
        let parts = [RestorePart {
            file: 1,
            members: vec!["My Folder/sub".into()],
            encryption: None,
            block_size_kib: 64,
        }];
        let out = run(&restore_script(&tape_s, &s, &parts, &dest, None));
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(
            std::fs::read_to_string(dest.join("My Folder/sub/a.txt")).unwrap(),
            "hello tape"
        );
        assert!(!dest.join("single file.bin").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
