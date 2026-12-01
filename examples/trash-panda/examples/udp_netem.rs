//! Raw-UDP prediction probe for `scripts/netem-bench.sh`: one native `cyg-client` joins the `town`
//! room over plain UDP, predicts its raccoon with the room's own `step`, walks for a while and
//! reports how often (and by how much) the server's answer moved the prediction.
//!
//!   cargo run -p trash-panda --example udp_netem -- <http host:port> [seconds]
//!
//! Prints one JSON line: `{"transport":"udp","corrections":N,"one_step":N,"max":m,"acks":N,...}`.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use cyg_client::interpolation::FieldRule;
use cyg_client::{ClientEvent, ClientState, Heartbeat, ReconnectPolicy};
use cyg_shared_engine::wasm_step::PredictState;
use engine_sdk::CygInput;
use smol_str::SmolStr;
use trash_panda::sim::predict::{Cmd, World, predict_step_fn};
use trash_panda::sim::step::PlayerMotion;

fn step(values: &mut [f32], cmd: &[u8]) {
    let mut raccoon = PlayerMotion::load(values);
    if let Some(cmd) = <Cmd as engine_sdk::CygInput>::decode_input(cmd) {
        predict_step_fn(&mut raccoon, &cmd, &World::default());
    }
    raccoon.store(values);
}

fn matchmake(http: &str) -> (String, u16) {
    let body = r#"{"name":"udp","look":0}"#;
    let mut stream = TcpStream::connect(http).expect("http");
    write!(
        stream,
        "POST /matchmake/joinOrCreate/town HTTP/1.0\r\nHost: {http}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let json = response.split("\r\n\r\n").nth(1).expect("response body");
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_else(|e| panic!("{e}: {response}"));
    (
        v["seatToken"].as_str().expect("seatToken").to_owned(),
        v["udpPort"].as_u64().expect("udpPort") as u16,
    )
}

fn main() {
    let mut args = std::env::args().skip(1);
    let http = args.next().expect("http host:port");
    let secs: f64 = args.next().map_or(6.0, |s| s.parse().unwrap());
    let (token, udp_port) = matchmake(&http);
    let host = http.split(':').next().unwrap();

    let mut c = ClientState::new();
    c.join_udp(&format!("{host}:{udp_port}"), &token, ReconnectPolicy::default(), Heartbeat::default())
        .expect("udp");

    let started = Instant::now();
    let mut player = None;
    while player.is_none() && started.elapsed() < Duration::from_secs(10) {
        c.poll_net();
        while let Some(e) = c.pop_event() {
            if let ClientEvent::Joined { player_id } = e {
                player = Some(player_id);
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let player = player.expect("joined");
    while c.get_f32(player, "x").is_none() && started.elapsed() < Duration::from_secs(10) {
        c.poll_net();
        std::thread::sleep(Duration::from_millis(2));
    }
    let fields = PlayerMotion::FIELDS.iter().map(|f| (SmolStr::new(*f), FieldRule::default())).collect();
    c.predict(player, fields);

    let cmd = Cmd::Frame { mx: 100, mz: 0, throttle: 0, steer: 0, aim: std::f32::consts::FRAC_PI_2, pitch: 0, buttons: 0, weapon: 0 }
        .encode_input();
    let (mut corrections, mut one_step) = (0u32, 0u32);
    let mut max_mag = 0.0f32;
    let mut mags = Vec::new();
    let interval = Duration::from_micros(33_333);
    let mut next = Instant::now();
    let end = Instant::now() + Duration::from_secs_f64(secs);
    // the first second only warms the link and the clock up
    let measure_from = Instant::now() + Duration::from_secs(1);
    while Instant::now() < end {
        if Instant::now() >= next {
            c.send_predicted_command_net(&cmd, step);
            next += interval;
        }
        c.poll_net();
        // the same rebuild the browser's `Reconciler` runs when a patch or an ack lands
        let before = c.predicted().map(<[f32]>::to_vec);
        let mut probe = Vec::new();
        c.predicted_view(0.0, 1e-9, step, &mut probe);
        if let (Some(before), Some(after)) = (before, c.predicted()) {
            let d = |i: usize| (after[i] - before[i]).abs();
            let mag = (d(0).powi(2) + d(1).powi(2) + d(2).powi(2)).sqrt();
            if mag > 1e-4 && Instant::now() >= measure_from {
                corrections += 1;
                mags.push(mag);
                max_mag = max_mag.max(mag);
                if (0.1..0.4).contains(&mag) {
                    one_step += 1;
                }
            }
        }
        while c.pop_event().is_some() {}
        std::thread::sleep(Duration::from_millis(1));
    }
    let acked = c.command_ack().map_or(0, |(n, _)| n);
    mags.sort_by(f32::total_cmp);
    let median = mags.get(mags.len() / 2).copied().unwrap_or(0.0);
    println!(
        "{{\"transport\":\"udp\",\"corrections\":{corrections},\"one_step\":{one_step},\"max\":{max_mag:.3},\"median\":{median:.3},\"acked\":{acked},\"sent\":{}}}",
        c.last_command()
    );
    c.leave_net();
}
