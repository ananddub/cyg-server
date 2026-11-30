use std::path::Path;

use comfy_table::{Cell, Color, Table, presets::UTF8_FULL};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct LoadtestReport {
    pub mode: String,
    pub transport: String,
    pub clients_requested: usize,
    pub clients_connected: u64,
    pub errors: u64,
    pub success_rate_pct: f64,
    pub duration_secs: f64,
    pub tx_packets: u64,
    pub rx_packets: u64,
    pub tx_pps: f64,
    pub rx_pps: f64,
    pub tx_mb: f64,
    pub rx_mb: f64,
    pub latency_p50_ms: Option<f64>,
    pub latency_p95_ms: Option<f64>,
    pub latency_p99_ms: Option<f64>,
    pub latency_max_ms: Option<f64>,
}

impl LoadtestReport {
    pub fn print_table(&self) {
        let mut table = Table::new();
        table.load_preset(UTF8_FULL);
        table.set_header(vec!["Metric", "Value"]);
        table.add_row(vec![
            Cell::new("Mode / Transport"),
            Cell::new(format!("{} / {}", self.mode, self.transport)),
        ]);
        table.add_row(vec![
            Cell::new("Connected"),
            Cell::new(format!(
                "{}/{} ({:.1}%)",
                self.clients_connected, self.clients_requested, self.success_rate_pct
            ))
            .fg(if self.errors == 0 {
                Color::Green
            } else {
                Color::Yellow
            }),
        ]);
        table.add_row(vec![
            Cell::new("Errors"),
            Cell::new(self.errors.to_string()).fg(if self.errors == 0 {
                Color::Green
            } else {
                Color::Red
            }),
        ]);
        table.add_row(vec![
            Cell::new("Duration"),
            Cell::new(format!("{:.2}s", self.duration_secs)),
        ]);
        table.add_row(vec![
            Cell::new("TX Throughput"),
            Cell::new(format!(
                "{} pkts ({:.1} pps, {:.2} MB)",
                self.tx_packets, self.tx_pps, self.tx_mb
            )),
        ]);
        table.add_row(vec![
            Cell::new("RX Throughput"),
            Cell::new(format!(
                "{} pkts ({:.1} pps, {:.2} MB)",
                self.rx_packets, self.rx_pps, self.rx_mb
            )),
        ]);
        if let (Some(p50), Some(p95), Some(p99), Some(max)) = (
            self.latency_p50_ms,
            self.latency_p95_ms,
            self.latency_p99_ms,
            self.latency_max_ms,
        ) {
            table.add_row(vec![
                Cell::new("Latency (ms)"),
                Cell::new(format!("p50={p50:.2}  p95={p95:.2}  p99={p99:.2}  max={max:.2}")),
            ]);
        }
        println!("\n{table}");
    }

    pub fn write_json(&self, path: &Path) -> anyhow::Result<()> {
        let json = serde_json::to_string_pretty(self)?;
        std::fs::write(path, json)?;
        println!("Report saved to {}", path.display());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(lat: bool) -> LoadtestReport {
        LoadtestReport {
            mode: "udp".into(),
            transport: "udp".into(),
            clients_requested: 10,
            clients_connected: 9,
            errors: 1,
            success_rate_pct: 90.0,
            duration_secs: 2.0,
            tx_packets: 100,
            rx_packets: 90,
            tx_pps: 50.0,
            rx_pps: 45.0,
            tx_mb: 0.1,
            rx_mb: 0.09,
            latency_p50_ms: lat.then_some(1.0),
            latency_p95_ms: lat.then_some(2.0),
            latency_p99_ms: lat.then_some(3.0),
            latency_max_ms: lat.then_some(4.0),
        }
    }

    #[test]
    fn json_roundtrip_to_file() {
        let path = std::env::temp_dir().join(format!("cyg-loadtest-{}.json", std::process::id()));
        sample(true).write_json(&path).unwrap();
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(v["clients_connected"], 9);
        assert_eq!(v["latency_p99_ms"], 3.0);
    }

    #[test]
    fn json_none_latency_is_null() {
        let v = serde_json::to_value(sample(false)).unwrap();
        assert!(v["latency_p50_ms"].is_null());
    }

    #[test]
    fn write_json_bad_path_errors() {
        assert!(sample(false).write_json(Path::new("/nonexistent-dir/x/y.json")).is_err());
    }

    #[test]
    fn print_table_does_not_panic() {
        sample(true).print_table();
        sample(false).print_table();
    }
}
