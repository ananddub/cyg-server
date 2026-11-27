# `engine-voice`

3D Spatial Proximity Voice router using `engine-spatial` and zero-copy `bytes::Bytes` audio frames.

---

## Architecture & Purpose

`engine-voice` routes real-time voice packets between peers inside a room based on 3D proximity and distance attenuation, avoiding unnecessary copies via `Bytes` reference-counted buffers.

---

## Module Breakdown

| File | Responsibility |
|---|---|
| [`src/lib.rs`](src/lib.rs) | Crate root re-exporting `VoiceRoom`, `VoiceConfig`, `VoicePacket`, `RoutedVoicePacket`, `VoicePeerId`. |
| [`src/room.rs`](src/room.rs) | `VoiceRoom` maintaining peer 3D positions and routing incoming voice frames to nearby listeners. |
| [`src/types.rs`](src/types.rs) | `VoiceConfig` (max distance, falloff), `VoicePacket`, `RoutedVoicePacket`, `VoicePeerId`. |

---

## Testing

```bash
cargo test -p engine-voice
```
