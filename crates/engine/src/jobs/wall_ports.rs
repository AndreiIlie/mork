use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use mork_types::config::Config;

use crate::paths::Home;

pub(super) const FILE: &str = "wall-service-ports.json";
const TUNNELS: &str = "wall-tunnel-ports.lock";

pub(crate) fn service_ports(config: &Config, web: Option<u16>) -> BTreeSet<u16> {
    config.tunnels.values().map(|t| t.port).chain(web).collect()
}

// Also resolves the pages the bridge serves, returned with the bound port so the dashboard checks the same ones.
pub(crate) fn start(
    home: &Home,
    config: &Config,
    bin: &Path,
) -> io::Result<(BTreeSet<u16>, Option<u16>, Option<PathBuf>)> {
    // Surviving proxies lock this same inode through connect, including while an ephemeral port is assigned.
    let file = OpenOptions::new().create(true).truncate(false).write(true).open(home.root().join(FILE))?;
    file.lock()?;
    OpenOptions::new().create(true).append(true).open(home.root().join(TUNNELS))?;
    file.set_len(0)?;
    let assets = crate::web::resolve_assets(bin, config.mork.web_assets.as_deref());
    let web =
        config.mork.web_port.and_then(|port| crate::web::start(home, port, assets.clone())).map(|addr| addr.port());
    let ports = service_ports(config, web);
    serde_json::to_writer(&file, &ports)?;
    Ok((ports, web, assets))
}

pub(crate) struct PortEdit {
    file: File,
    previous: BTreeSet<u16>,
}

impl PortEdit {
    pub(crate) fn prepare(home: &Home, previous: &BTreeSet<u16>, next: &BTreeSet<u16>) -> io::Result<Self> {
        let file = OpenOptions::new().write(true).open(home.root().join(FILE))?;
        file.lock()?;
        let edit = Self { file, previous: previous.clone() };
        if let Err(e) = edit.write(next) {
            edit.rollback()?;
            return Err(e);
        }
        Ok(edit)
    }

    fn write(&self, ports: &BTreeSet<u16>) -> io::Result<()> {
        use std::io::{Seek, SeekFrom};
        let mut file = &self.file;
        file.seek(SeekFrom::Start(0))?;
        file.set_len(0)?;
        serde_json::to_writer(file, ports)?;
        Ok(())
    }

    pub(crate) fn rollback(self) -> io::Result<()> {
        self.write(&self.previous)
    }
}

pub(super) fn connect(file: &Path, addr: SocketAddr) -> io::Result<Option<TcpStream>> {
    let Some(_guard) = permit(file, addr.port())? else { return Ok(None) };
    TcpStream::connect_timeout(&addr, Duration::from_secs(10)).map(Some)
}

fn permit(file: &Path, port: u16) -> io::Result<Option<File>> {
    let (guard, ports) = locked_ports(file)?;
    // A removed tunnel may still own its port. New tunnels can only open on a currently reserved port.
    let free = !ports.contains(&port) && mork_sys::byte_is_free(&File::open(file.with_file_name(TUNNELS))?, port)?;
    Ok(free.then_some(guard))
}

pub(super) fn tunnel_input(home: &Home, port: u16) -> io::Result<File> {
    let (_guard, ports) = locked_ports(&home.root().join(FILE))?;
    if !ports.contains(&port) {
        return Err(io::Error::other(format!("local port {port} is not reserved for the tunnel")));
    }
    // SSH and its guard inherit only this port's lock, so neither can hold up publication during reload.
    let input = File::open(home.root().join(TUNNELS))?;
    mork_sys::hold_byte(&input, port)?;
    Ok(input)
}

fn locked_ports(path: &Path) -> io::Result<(File, BTreeSet<u16>)> {
    let file = File::open(path)?;
    file.lock_shared()?;
    let ports = serde_json::from_reader(&file)?;
    Ok((file, ports))
}

#[cfg(test)]
mod tests {
    // why: failure to open or lock a fixture file fails the reservation test.
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn edited_reservations_follow_the_file_held_by_running_walls() {
        let home = Home::new(std::env::temp_dir().join(crate::random::uuid().unwrap()));
        std::fs::create_dir(home.root()).unwrap();
        let path = home.root().join(FILE);
        let before = BTreeSet::from([4001]);
        let after = BTreeSet::from([4002]);
        std::fs::write(&path, "[4001]").unwrap();
        File::create(home.root().join(TUNNELS)).unwrap();
        let mut reader = File::open(&path).unwrap();
        let edit = PortEdit::prepare(&home, &before, &after).unwrap();
        edit.rollback().unwrap();
        assert_eq!(locked_ports(&path).unwrap().1, before);
        drop(PortEdit::prepare(&home, &before, &after).unwrap());
        assert_eq!(serde_json::from_reader::<_, BTreeSet<u16>>(&mut reader).unwrap(), after);
        assert!(permit(&path, 4002).unwrap().is_none());
        // A parallel fork can inherit an open file description, so test the unheld port before acquiring its lock.
        assert!(permit(&path, 4001).unwrap().is_some());

        drop(PortEdit::prepare(&home, &after, &before).unwrap());
        let _retiring = tunnel_input(&home, 4001).unwrap();
        drop(PortEdit::prepare(&home, &before, &after).unwrap());
        assert!(permit(&path, 4001).unwrap().is_none());
        std::fs::remove_dir_all(home.root()).unwrap();
    }
}
