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
