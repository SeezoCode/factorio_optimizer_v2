//! Port of tools/factorio-verify/verify.py Rcon and free_port: a minimal Source RCON client (what Factorio speaks).

use anyhow::{anyhow, bail, Result};
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::time::Duration;

/// A connection to the game's RCON port.
pub struct Rcon {
    sock: TcpStream,
    next_id: i32,
}

/// Why connecting failed: the port did not answer (try again), or the password was refused.
#[derive(Debug)]
pub enum ConnectError {
    Io(std::io::Error),
    Auth,
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectError::Io(e) => write!(f, "{e}"),
            ConnectError::Auth => write!(f, "RCON authentication failed"),
        }
    }
}

impl std::error::Error for ConnectError {}

impl Rcon {
    /// Connects to 127.0.0.1:[port] and logs in with [password]; reads wait [timeout] at most.
    pub fn connect(port: u16, password: &str, timeout: Duration) -> std::result::Result<Rcon, ConnectError> {
        let sock = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), timeout).map_err(ConnectError::Io)?;
        sock.set_read_timeout(Some(timeout)).map_err(ConnectError::Io)?;
        sock.set_write_timeout(Some(timeout)).map_err(ConnectError::Io)?;
        let mut r = Rcon { sock, next_id: 1 };
        match r.request(3, password) {
            Ok((-1, _)) => Err(ConnectError::Auth),
            Ok(_) => Ok(r),
            Err(e) => Err(ConnectError::Io(std::io::Error::other(e.to_string()))),
        }
    }

    /// Reads and writes wait [timeout] at most from now on (a command the game takes minutes over).
    pub fn set_timeout(&mut self, timeout: Duration) -> Result<()> {
        self.sock.set_read_timeout(Some(timeout))?;
        self.sock.set_write_timeout(Some(timeout))?;
        Ok(())
    }

    fn send(&mut self, kind: i32, body: &str) -> Result<i32> {
        let rid = self.next_id;
        self.next_id += 1;
        let data = body.as_bytes();
        let mut packet = Vec::with_capacity(data.len() + 14);
        packet.extend_from_slice(&(data.len() as i32 + 10).to_le_bytes());
        packet.extend_from_slice(&rid.to_le_bytes());
        packet.extend_from_slice(&kind.to_le_bytes());
        packet.extend_from_slice(data);
        packet.extend_from_slice(b"\0\0");
        self.sock.write_all(&packet)?;
        Ok(rid)
    }

    fn exact(&mut self, n: usize) -> Result<Vec<u8>> {
        let mut buf = vec![0u8; n];
        let mut got = 0;
        while got < n {
            let k = self.sock.read(&mut buf[got..])?;
            if k == 0 {
                bail!("RCON connection closed");
            }
            got += k;
        }
        Ok(buf)
    }

    fn read(&mut self) -> Result<(i32, i32, String)> {
        let size = i32::from_le_bytes(self.exact(4)?.try_into().expect("4 bytes"));
        let head = self.exact(8)?;
        let rid = i32::from_le_bytes(head[0..4].try_into().expect("4 bytes"));
        let kind = i32::from_le_bytes(head[4..8].try_into().expect("4 bytes"));
        let body = self.exact((size - 8).max(0) as usize)?;
        let body = &body[..body.len().saturating_sub(2)];
        Ok((rid, kind, String::from_utf8_lossy(body).into_owned()))
    }

    fn request(&mut self, kind: i32, body: &str) -> Result<(i32, String)> {
        let rid = self.send(kind, body)?;
        loop {
            let (got, _, text) = self.read()?;
            if got == rid || got == -1 {
                return Ok((got, text));
            }
        }
    }

    /// Runs a console command; its reply.
    pub fn command(&mut self, text: &str) -> Result<String> {
        Ok(self.request(2, text)?.1)
    }

    /// Runs a command that answers with JSON on its last line (an empty reply is `{}`).
    pub fn json(&mut self, text: &str) -> Result<Value> {
        let reply = self.command(text)?;
        let reply = reply.trim();
        if reply.is_empty() {
            return Ok(Value::Object(Default::default()));
        }
        let last = reply.lines().last().unwrap_or_default();
        serde_json::from_str(last).map_err(|_| {
            anyhow!(
                "unexpected reply to {}: {}",
                text.chars().take(40).collect::<String>(),
                reply.chars().take(500).collect::<String>()
            )
        })
    }
}

/// A free TCP port on 127.0.0.1.
pub fn free_tcp_port() -> Result<u16> {
    Ok(TcpListener::bind("127.0.0.1:0")?.local_addr()?.port())
}

/// A free UDP port on 127.0.0.1.
pub fn free_udp_port() -> Result<u16> {
    Ok(UdpSocket::bind("127.0.0.1:0")?.local_addr()?.port())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    /// A server that takes the login and answers every command with its text and a JSON line.
    #[test]
    fn talks_rcon() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let read_packet = |s: &mut TcpStream| -> Option<(i32, i32, String)> {
                let mut len = [0u8; 4];
                s.read_exact(&mut len).ok()?;
                let mut rest = vec![0u8; i32::from_le_bytes(len) as usize];
                s.read_exact(&mut rest).ok()?;
                let id = i32::from_le_bytes(rest[0..4].try_into().unwrap());
                let kind = i32::from_le_bytes(rest[4..8].try_into().unwrap());
                Some((id, kind, String::from_utf8_lossy(&rest[8..rest.len() - 2]).into_owned()))
            };
            let reply = |s: &mut TcpStream, id: i32, body: &str| {
                let mut p = vec![];
                p.extend_from_slice(&(body.len() as i32 + 10).to_le_bytes());
                p.extend_from_slice(&id.to_le_bytes());
                p.extend_from_slice(&0i32.to_le_bytes());
                p.extend_from_slice(body.as_bytes());
                p.extend_from_slice(b"\0\0");
                s.write_all(&p).unwrap();
            };
            let (id, kind, pw) = read_packet(&mut s).unwrap();
            assert_eq!((kind, pw.as_str()), (3, "secret"));
            reply(&mut s, id, "");
            while let Some((id, kind, text)) = read_packet(&mut s) {
                assert_eq!(kind, 2);
                reply(&mut s, id + 100, "stale"); // an answer to something else is skipped
                reply(&mut s, id, &format!("echo {text}\n{{\"ok\": 1}}\n"));
            }
        });
        let mut r = Rcon::connect(port, "secret", Duration::from_secs(5)).unwrap();
        assert_eq!(r.command("/x").unwrap(), "echo /x\n{\"ok\": 1}\n");
        assert_eq!(r.json("/y").unwrap(), serde_json::json!({"ok": 1}));
        drop(r);
        server.join().unwrap();
        assert!(free_tcp_port().unwrap() > 0 && free_udp_port().unwrap() > 0);
    }
}
