use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    os::{
        fd::AsRawFd,
        unix::{fs::MetadataExt, net::UnixStream},
    },
    path::{Path, PathBuf},
};

fn override_path() -> Result<Option<PathBuf>> {
    let pin = if let Some(path) = env::var_os("GRIDLOCK_DISCORD_EXE") {
        PathBuf::from(path)
    } else {
        let root = config()?;
        match fs::read_to_string(root.join("gridlock-discord/executable")) {
            Ok(path) => PathBuf::from(path.trim()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        }
    };
    ensure!(
        pin.is_absolute(),
        "Discord executable override must be absolute"
    );
    Ok(Some(pin.canonicalize().context(
        "Discord executable override missing. Update or remove the override.",
    )?))
}

fn config() -> Result<PathBuf> {
    Ok(env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or(home()?.join(".config")))
}
fn home() -> Result<PathBuf> {
    Ok(env::var_os("HOME").context("Missing HOME")?.into())
}

fn phoenix(path: &Path, root: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    let Some(version) = relative
        .iter()
        .next()
        .and_then(|v| v.to_str())
        .and_then(|v| v.strip_prefix("phoenix-"))
    else {
        return false;
    };
    let parts: Vec<_> = version.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        && relative == Path::new(&format!("phoenix-{version}/bin/discord-phoenix"))
}

fn recognized(exe: &Path) -> Result<bool> {
    let home = home()?;
    let sandbox = home.join(".var/app/com.discordapp.Discord");
    for root in [config()?.join("discord"), sandbox.join("config/discord")] {
        if phoenix(exe, &root) {
            return Ok(true);
        }
    }
    let mut candidates: Vec<PathBuf> = [
        "/opt/discord/Discord",
        "/usr/share/discord/Discord",
        "/usr/lib/discord/Discord",
        "/usr/share/discord/discord",
        "/opt/discord-phoenix/bin/discord-phoenix",
        "/usr/bin/discord-phoenix",
    ]
    .into_iter()
    .map(PathBuf::from)
    .collect();
    candidates.push(home.join(".local/opt/discord-phoenix/bin/discord-phoenix"));
    for base in [
        PathBuf::from("/var/lib/flatpak"),
        home.join(".local/share/flatpak"),
    ] {
        let files = base.join("app/com.discordapp.Discord/current/active/files");
        for rel in [
            "discord/Discord",
            "share/discord/Discord",
            "discord/discord",
        ] {
            candidates.push(files.join(rel));
        }
    }
    Ok(candidates
        .iter()
        .any(|p| p.canonicalize().is_ok_and(|v| v == exe)))
}

fn verify(stream: &UnixStream, pin: Option<&Path>) -> Result<()> {
    let mut peer = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut n = size_of::<libc::ucred>() as libc::socklen_t;
    // Verify the kernel-reported peer before sending even the handshake.
    unsafe {
        ensure!(
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&raw mut peer).cast(),
                &mut n
            ) == 0
                && peer.uid == libc::geteuid(),
            "Unexpected Discord socket owner"
        );
    }
    let proc = PathBuf::from(format!("/proc/{}/exe", peer.pid));
    let exe = proc.read_link().context("Cannot verify Discord process")?;
    if let Some(expected) = pin {
        ensure!(
            expected == exe,
            "Discord does not match the executable override"
        );
    } else {
        ensure!(
            recognized(&exe)?,
            "Unrecognized Discord installation. Check the executable override."
        );
    }
    let running = proc.metadata()?;
    let installed = exe.metadata()?;
    ensure!(
        running.dev() == installed.dev()
            && running.ino() == installed.ino()
            && (installed.uid() == 0 || installed.uid() == peer.uid)
            && installed.mode() & 0o022 == 0,
        "Discord executable changed or has unsafe permissions"
    );
    Ok(())
}

pub fn connect() -> Result<UnixStream> {
    let pin = override_path()?;
    let paths = if let Some(socket) = env::var_os("GRIDLOCK_DISCORD_SOCKET") {
        vec![PathBuf::from(socket)]
    } else {
        let runtime =
            PathBuf::from(env::var_os("XDG_RUNTIME_DIR").context("Missing runtime directory")?);
        let mut paths = vec![];
        for i in 0..10 {
            for dir in ["", "app/com.discordapp.Discord"] {
                paths.push(runtime.join(dir).join(format!("discord-ipc-{i}")));
            }
        }
        paths
    };
    let mut failure = None;
    for path in paths {
        match UnixStream::connect(path) {
            Ok(stream) => match verify(&stream, pin.as_deref()) {
                Ok(()) => return Ok(stream),
                Err(e) => {
                    failure.get_or_insert(e);
                }
            },
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                ) => {}
            Err(e) => {
                failure.get_or_insert(e.into());
            }
        }
    }
    Err(failure.unwrap_or_else(|| anyhow::anyhow!("Discord unavailable")))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions() {
        let root = Path::new("/home/test/.config/discord");
        for v in ["2.0.102204", "2.1.0"] {
            assert!(phoenix(
                &root.join(format!("phoenix-{v}/bin/discord-phoenix")),
                root
            ))
        }
        for bad in [
            "phoenix-dev/bin/discord-phoenix",
            "phoenix-2.0./bin/discord-phoenix",
            "phoenix-2.0.1/other/bin/discord-phoenix",
            "/tmp/phoenix-2.0.1/bin/discord-phoenix",
        ] {
            assert!(!phoenix(&root.join(bad), root))
        }
    }
    #[test]
    fn reject_unrecognized_peer() {
        let (s, _other) = UnixStream::pair().unwrap();
        assert!(verify(&s, None).is_err());
        assert!(verify(&s, Some(Path::new("/other"))).is_err());
        verify(&s, Some(&env::current_exe().unwrap())).unwrap();
    }
}
