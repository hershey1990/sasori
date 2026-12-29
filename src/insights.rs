//! Local system insights for the Corte 5 info panel: listening TCP ports and
//! lightweight resource/usage counts. Commands run off the UI thread and are
//! parsed defensively; unsupported systems simply report no port list.

use crate::spawn;
use std::process::Stdio;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortInfo {
    pub port: u16,
    pub process: String,
}

/// Parses `Get-NetTCPConnection` or `ss -ltnp` text into unique ports.
pub fn parse_ports(platform: &str, text: &str) -> Vec<PortInfo> {
    let mut ports = Vec::new();
    let mut push = |port: u16, process: String| {
        if port > 0 && !ports.iter().any(|item: &PortInfo| item.port == port) {
            ports.push(PortInfo { port, process });
        }
    };
    if platform == "windows" {
        for line in text.lines() {
            let mut parts = line.split_whitespace();
            let Some(port) = parts.next().and_then(|port| port.parse::<u16>().ok()) else { continue };
            let process = parts.next().unwrap_or("unknown").trim_matches('"').to_owned();
            push(port, process);
        }
    } else {
        for line in text.lines().skip(1) {
            let tokens: Vec<&str> = line.split_whitespace().collect();
            for token in tokens.iter().rev() {
                if let Some((_, port)) = token.rsplit_once(':')
                    && let Ok(port) = port.parse::<u16>()
                {
                    let process = tokens
                        .last()
                        .and_then(|value| value.split('"').nth(1))
                        .or_else(|| tokens.last().and_then(|value| value.split('/').nth(1)))
                        .unwrap_or("unknown")
                        .to_owned();
                    push(port, process);
                    break;
                }
            }
        }
    }
    ports.sort_by_key(|item| item.port);
    ports
}

/// Scans local listening TCP ports. Never called on the UI thread.
pub fn listening_ports() -> Vec<PortInfo> {
    if cfg!(windows) {
        let mut command = spawn::command("powershell");
        command
            .args([
                "-NoProfile",
                "-Command",
                "Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue | Sort-Object LocalPort | ForEach-Object { \"$($_.LocalPort) $($_.OwningProcess)\" } | Select-Object -Unique",
            ])
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        let output = command.output().ok();
        let Some(output) = output.filter(|output| output.status.success()) else { return Vec::new() };
        let text = String::from_utf8_lossy(&output.stdout);
        // Resolve owning PIDs to process names with one extra table lookup.
        let mut ports = parse_ports("windows", &text);
        if ports.is_empty() {
            return ports;
        }
        let mut names = spawn::command("powershell");
        names
            .args([
                "-NoProfile",
                "-Command",
                "Get-Process -ErrorAction SilentlyContinue | ForEach-Object { \"$($_.Id) $($_.ProcessName)\" }",
            ])
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        if let Some(output) = names.output().ok().filter(|output| output.status.success()) {
            let table: std::collections::HashMap<u16, String> = String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter_map(|line| {
                    let (pid, name) = line.split_once(' ')?;
                    Some((pid.trim().parse::<u16>().ok()?, name.trim().to_owned()))
                })
                .collect();
            for port in &mut ports {
                if let Ok(pid) = port.process.parse::<u16>()
                    && let Some(name) = table.get(&pid)
                {
                    port.process = name.clone();
                }
            }
        }
        ports
    } else {
        let mut command = spawn::command("ss");
        command.args(["-ltnp"]).stdin(Stdio::null()).stderr(Stdio::null());
        let output = command.output().or_else(|_| {
            let mut lsof = spawn::command("lsof");
            lsof.args(["-nP", "-iTCP", "-sTCP:LISTEN"]).stdin(Stdio::null()).stderr(Stdio::null()).output()
        });
        let Some(output) = output.ok().filter(|output| output.status.success()) else { return Vec::new() };
        parse_ports("unix", &String::from_utf8_lossy(&output.stdout))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_windows_and_unix_listening_ports() {
        let win = parse_ports("windows", "3000 1234\n8080 99\n3000 1234\n");
        assert_eq!(win[0], PortInfo { port: 3000, process: "1234".into() });
        assert_eq!(win.len(), 2);
        let unix = parse_ports("unix", "State Recv-Q Send-Q Local Address:Port Peer Address:Port Process\nLISTEN 0 4096 127.0.0.1:5173 0.0.0.0:* users:((\"node\",pid=42,fd=7))\n");
        assert_eq!(unix, vec![PortInfo { port: 5173, process: "node".into() }]);
    }
}
