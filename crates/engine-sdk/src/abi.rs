//! Core WASM (`env`) host ABI bindings for `engine-sdk`, with native host stubs for `cargo test`.

#[derive(Debug, Clone, Copy, Default)]
pub struct RayHit {
    pub hit: bool,
    pub entity_id: i32,
    pub toi: f32,
}

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "env")]
unsafe extern "C" {
    fn host_send_to(player_id: i32, reliable: i32, ptr: *const u8, len: i32);
    fn host_broadcast(reliable: i32, ptr: *const u8, len: i32);
    fn host_send_msg(
        player_id: i32,
        kind_ptr: *const u8,
        kind_len: i32,
        ptr: *const u8,
        len: i32,
    );
    fn host_emit_msg(kind_ptr: *const u8, kind_len: i32, ptr: *const u8, len: i32);
    fn host_emit_msg_except(
        except_player_id: i32,
        kind_ptr: *const u8,
        kind_len: i32,
        ptr: *const u8,
        len: i32,
    );
    fn host_sync_state(reliable: i32, ptr: *const u8, len: i32);
    fn host_sync_timed(
        player_id: i32,
        s_now_ms: u32,
        input_seq: u32,
        reliable: i32,
        ptr: *const u8,
        len: i32,
    );
    #[link_name = "host_random_u32"]
    fn raw_random_u32() -> u32;
    fn host_abi_version() -> u32;
    fn host_room_id(out_ptr: *mut u8, max_len: i32) -> i32;
    fn host_kick_player(player_id: i32);
    fn host_finish_match(winner_id: i32);
    fn host_spatial_upsert(entity_id: i32, x: f32, y: f32);
    fn host_spatial_remove(entity_id: i32);
    fn host_spatial_query(
        x: f32,
        y: f32,
        radius: f32,
        out_ptr: *mut i32,
        max_results: i32,
    ) -> i32;
    fn host_spatial3d_upsert(entity_id: i32, x: f32, y: f32, z: f32);
    fn host_spatial3d_remove(entity_id: i32);
    fn host_spatial3d_query(
        x: f32,
        y: f32,
        z: f32,
        radius: f32,
        out_ptr: *mut i32,
        max_results: i32,
    ) -> i32;
    fn host_physics_spawn_body(entity_id: i32, kind: i32, x: f32, y: f32, radius: f32) -> i32;
    fn host_physics_step(dt: f32);
    fn host_physics3d_spawn_body(
        entity_id: i32,
        kind: i32,
        x: f32,
        y: f32,
        z: f32,
        radius: f32,
    ) -> i32;
    fn host_physics3d_step(dt: f32);
    fn host_physics_raycast(
        ox: f32,
        oy: f32,
        dx: f32,
        dy: f32,
        max_toi: f32,
        out_ptr: *mut u8,
    ) -> i32;
    fn host_physics3d_raycast(
        ox: f32,
        oy: f32,
        oz: f32,
        dx: f32,
        dy: f32,
        dz: f32,
        max_toi: f32,
        out_ptr: *mut u8,
    ) -> i32;
    fn host_nav_init_grid(w: i32, h: i32) -> i32;
    fn host_nav_set_blocked(x: i32, y: i32, blocked: i32);
    fn host_nav_find_path(
        sx: i32,
        sy: i32,
        gx: i32,
        gy: i32,
        out_ptr: *mut i32,
        max_points: i32,
    ) -> i32;
    fn host_clock_ticks() -> i32;
    fn host_clock_ms() -> f64;
    fn host_set_metadata(ptr: *const u8, len: i32);
    fn host_set_private(private: i32);
    fn host_set_unlisted(unlisted: i32);
    fn host_set_locked(locked: i32);
    fn host_set_max_clients(max_clients: i32);
    fn host_interest_set(entity_id: i32, x: f32, y: f32);
    fn host_interest_observe(player_id: i32, x: f32, y: f32, radius: f32);
    fn host_interest_budget(bytes: i32);
    fn host_view_add(player_id: i32, entity_id: i32);
    fn host_view_remove(player_id: i32, entity_id: i32);
    fn host_view_has(player_id: i32, entity_id: i32) -> i32;
    fn host_client_rtt(player_id: i32) -> f32;
    fn host_client_jitter(player_id: i32) -> f32;
    fn host_set_view_delay(player_id: i32, delay_ms: f32);
    fn host_rewind_record(entity_id: i32, x: f32, y: f32, z: f32);
    fn host_rewind_sample(entity_id: i32, target_tick: f32, out_ptr: *mut f32) -> i32;
    fn host_rewind_at_rtt(
        entity_id: i32,
        player_id: i32,
        tick_rate: f32,
        out_ptr: *mut f32,
    ) -> i32;
    fn host_rewind_remove(entity_id: i32);
    fn host_rewind_record_pose(
        entity_id: i32,
        x: f32,
        y: f32,
        z: f32,
        qx: f32,
        qy: f32,
        qz: f32,
        qw: f32,
    );
    fn host_hitbox_sphere(entity_id: i32, part: i32, x: f32, y: f32, z: f32, radius: f32);
    fn host_hitbox_box(
        entity_id: i32,
        part: i32,
        x: f32,
        y: f32,
        z: f32,
        half_x: f32,
        half_y: f32,
        half_z: f32,
    );
    fn host_hitbox_capsule(
        entity_id: i32,
        part: i32,
        ax: f32,
        ay: f32,
        az: f32,
        bx: f32,
        by: f32,
        bz: f32,
        radius: f32,
    );
    fn host_hitbox_clear(entity_id: i32);
    fn host_rewind_sweep(
        shooter: i32,
        ox: f32,
        oy: f32,
        oz: f32,
        dx: f32,
        dy: f32,
        dz: f32,
        max_distance: f32,
        radius: f32,
        ignore: i32,
        out_ptr: *mut u32,
    ) -> i32;
    fn host_rewind_blast(
        shooter: i32,
        x: f32,
        y: f32,
        z: f32,
        radius: f32,
        ignore: i32,
        walls_shield: i32,
        out_ptr: *mut u32,
        max_hits: i32,
    ) -> i32;
    fn host_wall_box(
        x: f32,
        y: f32,
        z: f32,
        half_x: f32,
        half_y: f32,
        half_z: f32,
        qx: f32,
        qy: f32,
        qz: f32,
        qw: f32,
    );
    fn host_wall_sphere(x: f32, y: f32, z: f32, radius: f32);
    fn host_wall_capsule(ax: f32, ay: f32, az: f32, bx: f32, by: f32, bz: f32, radius: f32);
    fn host_wall_clear();
    fn host_rewind_raycast(
        shooter: i32,
        ox: f32,
        oy: f32,
        oz: f32,
        dx: f32,
        dy: f32,
        dz: f32,
        max_distance: f32,
        ignore: i32,
        out_ptr: *mut u32,
    ) -> i32;
    fn host_register_schema(ptr: *const u8, len: i32);
    fn host_option(
        scope: i32,
        player_id: i32,
        key_ptr: *const u8,
        key_len: i32,
        out_ptr: *mut u8,
        max_len: i32,
    ) -> i32;
    fn host_webhook(
        request_id: i32,
        event_ptr: *const u8,
        event_len: i32,
        ptr: *const u8,
        len: i32,
    ) -> i32;
    fn host_backend_emit(
        event_ptr: *const u8,
        event_len: i32,
        ptr: *const u8,
        len: i32,
    ) -> i32;
    fn host_backend_connected() -> i32;
    fn host_allow_reconnection(player_id: i32, seconds: i32);
    fn host_physics_position(entity_id: i32, out_ptr: *mut f32) -> i32;
    fn host_physics3d_position(entity_id: i32, out_ptr: *mut f32) -> i32;
    fn host_voice_set_position(player_id: i32, x: f32, y: f32, z: f32);
    fn host_voice_set_mute(player_id: i32, muted: i32);
    fn host_voice_set_deafened(player_id: i32, deafened: i32);
    fn host_voice_set_peer_mute(listener_id: i32, speaker_id: i32, muted: i32);
    fn host_auth_error(player_id: i32, code: i32, ptr: *const u8, len: i32);
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
mod stubs {
    pub(super) unsafe fn host_send_to(_: i32, _: i32, _: *const u8, _: i32) {}
    pub(super) unsafe fn host_broadcast(_: i32, _: *const u8, _: i32) {}
    pub(super) unsafe fn host_send_msg(_: i32, _: *const u8, _: i32, _: *const u8, _: i32) {}
    pub(super) unsafe fn host_emit_msg(_: *const u8, _: i32, _: *const u8, _: i32) {}
    pub(super) unsafe fn host_emit_msg_except(_: i32, _: *const u8, _: i32, _: *const u8, _: i32) {}
    pub(super) unsafe fn host_sync_state(_: i32, _: *const u8, _: i32) {}
    pub(super) unsafe fn host_sync_timed(_: i32, _: u32, _: u32, _: i32, _: *const u8, _: i32) {}
    pub(super) unsafe fn raw_random_u32() -> u32 {
        0
    }
    pub(super) unsafe fn host_abi_version() -> u32 {
        engine_constants::wasm::WASM_ABI_VERSION
    }
    pub(super) unsafe fn host_room_id(_: *mut u8, _: i32) -> i32 {
        0
    }
    pub(super) unsafe fn host_kick_player(_: i32) {}
    pub(super) unsafe fn host_finish_match(_: i32) {}
    pub(super) unsafe fn host_spatial_upsert(_: i32, _: f32, _: f32) {}
    pub(super) unsafe fn host_spatial_remove(_: i32) {}
    pub(super) unsafe fn host_spatial_query(_: f32, _: f32, _: f32, _: *mut i32, _: i32) -> i32 {
        0
    }
    pub(super) unsafe fn host_spatial3d_upsert(_: i32, _: f32, _: f32, _: f32) {}
    pub(super) unsafe fn host_spatial3d_remove(_: i32) {}
    pub(super) unsafe fn host_spatial3d_query(
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: *mut i32,
        _: i32,
    ) -> i32 {
        0
    }
    pub(super) unsafe fn host_physics_spawn_body(_: i32, _: i32, _: f32, _: f32, _: f32) -> i32 {
        1
    }
    pub(super) unsafe fn host_physics_step(_: f32) {}
    pub(super) unsafe fn host_physics3d_spawn_body(
        _: i32,
        _: i32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
    ) -> i32 {
        1
    }
    pub(super) unsafe fn host_physics3d_step(_: f32) {}
    pub(super) unsafe fn host_nav_init_grid(_: i32, _: i32) -> i32 {
        0
    }
    pub(super) unsafe fn host_nav_set_blocked(_: i32, _: i32, _: i32) {}
    pub(super) unsafe fn host_nav_find_path(_: i32, _: i32, _: i32, _: i32, _: *mut i32, _: i32) -> i32 {
        0
    }
    pub(super) unsafe fn host_clock_ticks() -> i32 {
        0
    }
    pub(super) unsafe fn host_clock_ms() -> f64 {
        0.0
    }
    pub(super) unsafe fn host_set_metadata(_: *const u8, _: i32) {}
    pub(super) unsafe fn host_set_private(_: i32) {}
    pub(super) unsafe fn host_set_unlisted(_: i32) {}
    pub(super) unsafe fn host_set_locked(_: i32) {}
    pub(super) unsafe fn host_set_max_clients(_: i32) {}
    pub(super) unsafe fn host_interest_set(_: i32, _: f32, _: f32) {}
    pub(super) unsafe fn host_interest_observe(_: i32, _: f32, _: f32, _: f32) {}
    pub(super) unsafe fn host_interest_budget(_: i32) {}
    pub(super) unsafe fn host_view_add(_: i32, _: i32) {}
    pub(super) unsafe fn host_view_remove(_: i32, _: i32) {}
    pub(super) unsafe fn host_view_has(_: i32, _: i32) -> i32 {
        0
    }
    pub(super) unsafe fn host_client_rtt(_: i32) -> f32 {
        0.0
    }
    pub(super) unsafe fn host_client_jitter(_: i32) -> f32 {
        0.0
    }
    pub(super) unsafe fn host_set_view_delay(_: i32, _: f32) {}
    pub(super) unsafe fn host_rewind_record(_: i32, _: f32, _: f32, _: f32) {}
    pub(super) unsafe fn host_rewind_sample(_: i32, _: f32, _: *mut f32) -> i32 {
        0
    }
    pub(super) unsafe fn host_rewind_at_rtt(_: i32, _: i32, _: f32, _: *mut f32) -> i32 {
        0
    }
    pub(super) unsafe fn host_rewind_remove(_: i32) {}
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn host_rewind_record_pose(
        _: i32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
    ) {
    }
    pub(super) unsafe fn host_hitbox_sphere(_: i32, _: i32, _: f32, _: f32, _: f32, _: f32) {}
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn host_hitbox_box(
        _: i32,
        _: i32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
    ) {
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn host_hitbox_capsule(
        _: i32,
        _: i32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
    ) {
    }
    pub(super) unsafe fn host_hitbox_clear(_: i32) {}
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn host_rewind_sweep(
        _: i32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: i32,
        _: *mut u32,
    ) -> i32 {
        0
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn host_rewind_blast(
        _: i32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: i32,
        _: i32,
        _: *mut u32,
        _: i32,
    ) -> i32 {
        0
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn host_wall_box(
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
    ) {
    }
    pub(super) unsafe fn host_wall_sphere(_: f32, _: f32, _: f32, _: f32) {}
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn host_wall_capsule(
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
    ) {
    }
    pub(super) unsafe fn host_wall_clear() {}
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn host_rewind_raycast(
        _: i32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: i32,
        _: *mut u32,
    ) -> i32 {
        0
    }
    pub(super) unsafe fn host_register_schema(_: *const u8, _: i32) {}
    pub(super) unsafe fn host_option(
        _: i32,
        _: i32,
        _: *const u8,
        _: i32,
        _: *mut u8,
        _: i32,
    ) -> i32 {
        -1
    }
    pub(super) unsafe fn host_webhook(_: i32, _: *const u8, _: i32, _: *const u8, _: i32) -> i32 {
        0
    }
    pub(super) unsafe fn host_backend_emit(_: *const u8, _: i32, _: *const u8, _: i32) -> i32 {
        -1
    }
    pub(super) unsafe fn host_backend_connected() -> i32 {
        0
    }
    pub(super) unsafe fn host_allow_reconnection(_: i32, _: i32) {}
    pub(super) unsafe fn host_physics_position(_: i32, _: *mut f32) -> i32 {
        0
    }
    pub(super) unsafe fn host_physics3d_position(_: i32, _: *mut f32) -> i32 {
        0
    }
    pub(super) unsafe fn host_physics_raycast(
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: *mut u8,
    ) -> i32 {
        0
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn host_physics3d_raycast(
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: *mut u8,
    ) -> i32 {
        0
    }
    pub(super) unsafe fn host_voice_set_position(_: i32, _: f32, _: f32, _: f32) {}
    pub(super) unsafe fn host_voice_set_mute(_: i32, _: i32) {}
    pub(super) unsafe fn host_voice_set_deafened(_: i32, _: i32) {}
    pub(super) unsafe fn host_voice_set_peer_mute(_: i32, _: i32, _: i32) {}
    pub(super) unsafe fn host_auth_error(_: i32, _: i32, _: *const u8, _: i32) {}
}

#[cfg(all(not(target_arch = "wasm32"), test))]
mod stubs {
    use std::cell::RefCell;
    use std::collections::HashMap;

    #[derive(Debug, Clone)]
    pub(crate) struct MockHost {
        pub abi_version: u32,
        pub random_u32: u32,
        pub room_id: String,
        pub options: HashMap<(i32, i32, String), String>,
        pub spatial_count: i32,
        pub spatial3d_count: i32,
        pub physics_spawn_ok: bool,
        pub physics3d_spawn_ok: bool,
        pub physics_pos: Option<[f32; 2]>,
        pub physics3d_pos: Option<[f32; 3]>,
        pub physics_hit: Option<(i32, f32)>,
        pub physics3d_hit: Option<(i32, f32)>,
        pub nav_init_ok: bool,
        pub nav_path: Vec<i32>,
        pub clock_ticks: i32,
        pub clock_ms: f64,
        pub client_rtt: f32,
        pub client_jitter: f32,
        pub rewind_sample: Option<[f32; 3]>,
        pub rewind_at_rtt: Option<[f32; 3]>,
        pub rewind_hit: Option<[u32; 6]>,
        pub rewind_sweep: Option<(i32, [u32; 6])>,
        pub rewind_blast: Vec<[u32; 6]>,
        pub webhook_ok: bool,
        pub backend_enabled: bool,
        pub backend_connected: bool,
        pub backend_rc: Option<i32>,
        // Recorded calls
        pub sent_to: Vec<(i32, bool, Vec<u8>)>,
        pub broadcasts: Vec<(bool, Vec<u8>)>,
        pub sent_msgs: Vec<(i32, String, Vec<u8>)>,
        pub emitted_msgs: Vec<(String, Vec<u8>)>,
        pub emitted_msgs_except: Vec<(i32, String, Vec<u8>)>,
        pub synced_states: Vec<(bool, Vec<u8>)>,
        pub synced_timed: Vec<(i32, u32, u32, bool, Vec<u8>)>,
        pub kicked: Vec<i32>,
        pub winners: Vec<i32>,
        pub schemas: Vec<String>,
        pub reconnections: Vec<(i32, i32)>,
        pub webhooks: Vec<(i32, String, String)>,
        pub backend_emits: Vec<(String, Vec<u8>)>,
        pub auth_errors: Vec<(i32, i32, String)>,
        pub ops: Vec<String>,
    }

    impl Default for MockHost {
        fn default() -> Self {
            Self {
                abi_version: engine_constants::wasm::WASM_ABI_VERSION,
                random_u32: 0,
                room_id: String::new(),
                options: HashMap::new(),
                spatial_count: 0,
                spatial3d_count: 0,
                physics_spawn_ok: true,
                physics3d_spawn_ok: true,
                physics_pos: None,
                physics3d_pos: None,
                physics_hit: None,
                physics3d_hit: None,
                nav_init_ok: true,
                nav_path: Vec::new(),
                clock_ticks: 0,
                clock_ms: 0.0,
                client_rtt: 0.0,
                client_jitter: 0.0,
                rewind_sample: None,
                rewind_at_rtt: None,
                rewind_hit: None,
                rewind_sweep: None,
                rewind_blast: Vec::new(),
                webhook_ok: true,
                backend_enabled: true,
                backend_connected: true,
                backend_rc: None,
                sent_to: Vec::new(),
                broadcasts: Vec::new(),
                sent_msgs: Vec::new(),
                emitted_msgs: Vec::new(),
                emitted_msgs_except: Vec::new(),
                synced_states: Vec::new(),
                synced_timed: Vec::new(),
                kicked: Vec::new(),
                winners: Vec::new(),
                schemas: Vec::new(),
                reconnections: Vec::new(),
                webhooks: Vec::new(),
                backend_emits: Vec::new(),
                auth_errors: Vec::new(),
                ops: Vec::new(),
            }
        }
    }

    thread_local! {
        static MOCK_HOST: RefCell<MockHost> = RefCell::new(MockHost::default());
    }

    pub(crate) fn with_mock_host<R>(f: impl FnOnce(&mut MockHost) -> R) -> R {
        MOCK_HOST.with(|cell| f(&mut cell.borrow_mut()))
    }

    pub(crate) fn reset_mock_host() {
        MOCK_HOST.with(|cell| *cell.borrow_mut() = MockHost::default());
    }

    unsafe fn slice_bytes<'a>(ptr: *const u8, len: i32) -> Vec<u8> {
        if ptr.is_null() || len <= 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(ptr, len as usize).to_vec() }
        }
    }

    unsafe fn slice_str(ptr: *const u8, len: i32) -> String {
        String::from_utf8_lossy(&unsafe { slice_bytes(ptr, len) }).into_owned()
    }

    pub(super) unsafe fn host_send_to(pid: i32, rel: i32, ptr: *const u8, len: i32) {
        let bytes = unsafe { slice_bytes(ptr, len) };
        with_mock_host(|h| h.sent_to.push((pid, rel != 0, bytes)));
    }
    pub(super) unsafe fn host_broadcast(rel: i32, ptr: *const u8, len: i32) {
        let bytes = unsafe { slice_bytes(ptr, len) };
        with_mock_host(|h| h.broadcasts.push((rel != 0, bytes)));
    }
    pub(super) unsafe fn host_send_msg(
        pid: i32,
        kptr: *const u8,
        klen: i32,
        ptr: *const u8,
        len: i32,
    ) {
        let kind = unsafe { slice_str(kptr, klen) };
        let bytes = unsafe { slice_bytes(ptr, len) };
        with_mock_host(|h| h.sent_msgs.push((pid, kind, bytes)));
    }
    pub(super) unsafe fn host_emit_msg(kptr: *const u8, klen: i32, ptr: *const u8, len: i32) {
        let kind = unsafe { slice_str(kptr, klen) };
        let bytes = unsafe { slice_bytes(ptr, len) };
        with_mock_host(|h| h.emitted_msgs.push((kind, bytes)));
    }
    pub(super) unsafe fn host_emit_msg_except(
        except_pid: i32,
        kptr: *const u8,
        klen: i32,
        ptr: *const u8,
        len: i32,
    ) {
        let kind = unsafe { slice_str(kptr, klen) };
        let bytes = unsafe { slice_bytes(ptr, len) };
        with_mock_host(|h| h.emitted_msgs_except.push((except_pid, kind, bytes)));
    }
    pub(super) unsafe fn host_sync_state(rel: i32, ptr: *const u8, len: i32) {
        let bytes = unsafe { slice_bytes(ptr, len) };
        with_mock_host(|h| h.synced_states.push((rel != 0, bytes)));
    }
    pub(super) unsafe fn host_sync_timed(
        pid: i32,
        s_now_ms: u32,
        seq: u32,
        rel: i32,
        ptr: *const u8,
        len: i32,
    ) {
        let bytes = unsafe { slice_bytes(ptr, len) };
        with_mock_host(|h| h.synced_timed.push((pid, s_now_ms, seq, rel != 0, bytes)));
    }
    pub(super) unsafe fn raw_random_u32() -> u32 {
        with_mock_host(|h| h.random_u32)
    }
    pub(super) unsafe fn host_abi_version() -> u32 {
        with_mock_host(|h| h.abi_version)
    }
    pub(super) unsafe fn host_room_id(out_ptr: *mut u8, max_len: i32) -> i32 {
        with_mock_host(|h| {
            let bytes = h.room_id.as_bytes();
            let cap = max_len.max(0) as usize;
            let n = bytes.len().min(cap);
            if !out_ptr.is_null() && n > 0 {
                unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_ptr, n) };
            }
            bytes.len() as i32
        })
    }
    pub(super) unsafe fn host_kick_player(pid: i32) {
        with_mock_host(|h| h.kicked.push(pid));
    }
    pub(super) unsafe fn host_finish_match(winner: i32) {
        with_mock_host(|h| h.winners.push(winner));
    }
    pub(super) unsafe fn host_spatial_upsert(id: i32, x: f32, y: f32) {
        with_mock_host(|h| h.ops.push(format!("spatial_upsert:{id}:{x}:{y}")));
    }
    pub(super) unsafe fn host_spatial_remove(id: i32) {
        with_mock_host(|h| h.ops.push(format!("spatial_remove:{id}")));
    }
    pub(super) unsafe fn host_spatial_query(_: f32, _: f32, _: f32, _: *mut i32, _: i32) -> i32 {
        with_mock_host(|h| h.spatial_count)
    }
    pub(super) unsafe fn host_spatial3d_upsert(id: i32, x: f32, y: f32, z: f32) {
        with_mock_host(|h| h.ops.push(format!("spatial3d_upsert:{id}:{x}:{y}:{z}")));
    }
    pub(super) unsafe fn host_spatial3d_remove(id: i32) {
        with_mock_host(|h| h.ops.push(format!("spatial3d_remove:{id}")));
    }
    pub(super) unsafe fn host_spatial3d_query(
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: *mut i32,
        _: i32,
    ) -> i32 {
        with_mock_host(|h| h.spatial3d_count)
    }
    pub(super) unsafe fn host_physics_spawn_body(
        id: i32,
        kind: i32,
        x: f32,
        y: f32,
        r: f32,
    ) -> i32 {
        with_mock_host(|h| {
            h.ops.push(format!("physics_spawn:{id}:{kind}:{x}:{y}:{r}"));
            i32::from(h.physics_spawn_ok)
        })
    }
    pub(super) unsafe fn host_physics_step(dt: f32) {
        with_mock_host(|h| h.ops.push(format!("physics_step:{dt}")));
    }
    pub(super) unsafe fn host_physics_raycast(
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        out_ptr: *mut u8,
    ) -> i32 {
        with_mock_host(|h| {
            let Some((eid, toi)) = h.physics_hit else {
                return 0;
            };
            let mut bytes = [0u8; 8];
            bytes[0..4].copy_from_slice(&eid.to_le_bytes());
            bytes[4..8].copy_from_slice(&toi.to_le_bytes());
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_ptr, 8) };
            1
        })
    }
    pub(super) unsafe fn host_physics3d_spawn_body(
        id: i32,
        kind: i32,
        x: f32,
        y: f32,
        z: f32,
        r: f32,
    ) -> i32 {
        with_mock_host(|h| {
            h.ops.push(format!("physics3d_spawn:{id}:{kind}:{x}:{y}:{z}:{r}"));
            i32::from(h.physics3d_spawn_ok)
        })
    }
    pub(super) unsafe fn host_physics3d_step(dt: f32) {
        with_mock_host(|h| h.ops.push(format!("physics3d_step:{dt}")));
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn host_physics3d_raycast(
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        out_ptr: *mut u8,
    ) -> i32 {
        with_mock_host(|h| {
            let Some((eid, toi)) = h.physics3d_hit else {
                return 0;
            };
            let mut bytes = [0u8; 8];
            bytes[0..4].copy_from_slice(&eid.to_le_bytes());
            bytes[4..8].copy_from_slice(&toi.to_le_bytes());
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_ptr, 8) };
            1
        })
    }
    pub(super) unsafe fn host_nav_init_grid(w: i32, h_: i32) -> i32 {
        with_mock_host(|h| {
            h.ops.push(format!("nav_init:{w}:{h_}"));
            i32::from(h.nav_init_ok)
        })
    }
    pub(super) unsafe fn host_nav_set_blocked(x: i32, y: i32, blocked: i32) {
        with_mock_host(|h| h.ops.push(format!("nav_block:{x}:{y}:{blocked}")));
    }
    pub(super) unsafe fn host_nav_find_path(
        _: i32,
        _: i32,
        _: i32,
        _: i32,
        out_ptr: *mut i32,
        max_pts: i32,
    ) -> i32 {
        with_mock_host(|h| {
            let pts = (h.nav_path.len() / 2).min(max_pts.max(0) as usize);
            if !out_ptr.is_null() && pts > 0 {
                unsafe { std::ptr::copy_nonoverlapping(h.nav_path.as_ptr(), out_ptr, pts * 2) };
            }
            pts as i32
        })
    }
    pub(super) unsafe fn host_clock_ticks() -> i32 {
        with_mock_host(|h| h.clock_ticks)
    }
    pub(super) unsafe fn host_clock_ms() -> f64 {
        with_mock_host(|h| h.clock_ms)
    }
    pub(super) unsafe fn host_set_metadata(ptr: *const u8, len: i32) {
        let s = if !ptr.is_null() && len > 0 {
            let bytes = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
            String::from_utf8_lossy(bytes).into_owned()
        } else {
            String::new()
        };
        with_mock_host(|h| h.ops.push(format!("set_metadata:{s}")));
    }
    pub(super) unsafe fn host_set_private(private: i32) {
        with_mock_host(|h| h.ops.push(format!("set_private:{private}")));
    }
    pub(super) unsafe fn host_set_unlisted(unlisted: i32) {
        with_mock_host(|h| h.ops.push(format!("set_unlisted:{unlisted}")));
    }
    pub(super) unsafe fn host_set_locked(locked: i32) {
        with_mock_host(|h| h.ops.push(format!("set_locked:{locked}")));
    }
    pub(super) unsafe fn host_set_max_clients(max_clients: i32) {
        with_mock_host(|h| h.ops.push(format!("set_max_clients:{max_clients}")));
    }
    pub(super) unsafe fn host_interest_set(entity_id: i32, x: f32, y: f32) {
        with_mock_host(|h| h.ops.push(format!("interest_set:{entity_id}:{x}:{y}")));
    }
    pub(super) unsafe fn host_interest_observe(player_id: i32, x: f32, y: f32, radius: f32) {
        with_mock_host(|h| h.ops.push(format!("interest_observe:{player_id}:{x}:{y}:{radius}")));
    }
    pub(super) unsafe fn host_interest_budget(bytes: i32) {
        with_mock_host(|h| h.ops.push(format!("interest_budget:{bytes}")));
    }
    pub(super) unsafe fn host_view_add(player_id: i32, entity_id: i32) {
        with_mock_host(|h| h.ops.push(format!("view_add:{player_id}:{entity_id}")));
    }
    pub(super) unsafe fn host_view_remove(player_id: i32, entity_id: i32) {
        with_mock_host(|h| h.ops.push(format!("view_remove:{player_id}:{entity_id}")));
    }
    pub(super) unsafe fn host_view_has(player_id: i32, entity_id: i32) -> i32 {
        with_mock_host(|h| {
            let add_pos = h.ops.iter().rposition(|o| o == &format!("view_add:{player_id}:{entity_id}"));
            let rm_pos = h.ops.iter().rposition(|o| o == &format!("view_remove:{player_id}:{entity_id}"));
            i32::from(match (add_pos, rm_pos) {
                (Some(a), Some(r)) => a > r,
                (Some(_), None) => true,
                _ => false,
            })
        })
    }
    pub(super) unsafe fn host_client_rtt(_: i32) -> f32 {
        with_mock_host(|h| h.client_rtt)
    }
    pub(super) unsafe fn host_client_jitter(_: i32) -> f32 {
        with_mock_host(|h| h.client_jitter)
    }
    pub(super) unsafe fn host_set_view_delay(pid: i32, ms: f32) {
        with_mock_host(|h| h.ops.push(format!("view_delay:{pid}:{ms}")));
    }
    pub(super) unsafe fn host_rewind_record(id: i32, x: f32, y: f32, z: f32) {
        with_mock_host(|h| h.ops.push(format!("rewind_record:{id}:{x}:{y}:{z}")));
    }
    pub(super) unsafe fn host_rewind_sample(_: i32, _: f32, out_ptr: *mut f32) -> i32 {
        with_mock_host(|h| {
            let Some(p) = h.rewind_sample else { return 0 };
            unsafe { std::ptr::copy_nonoverlapping(p.as_ptr(), out_ptr, 3) };
            1
        })
    }
    pub(super) unsafe fn host_rewind_at_rtt(_: i32, _: i32, _: f32, out_ptr: *mut f32) -> i32 {
        with_mock_host(|h| {
            let Some(p) = h.rewind_at_rtt else { return 0 };
            unsafe { std::ptr::copy_nonoverlapping(p.as_ptr(), out_ptr, 3) };
            1
        })
    }
    pub(super) unsafe fn host_rewind_remove(id: i32) {
        with_mock_host(|h| h.ops.push(format!("rewind_remove:{id}")));
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn host_rewind_record_pose(
        id: i32,
        x: f32,
        y: f32,
        z: f32,
        qx: f32,
        qy: f32,
        qz: f32,
        qw: f32,
    ) {
        with_mock_host(|h| {
            h.ops
                .push(format!("rewind_pose:{id}:{x}:{y}:{z}:{qx}:{qy}:{qz}:{qw}"));
        });
    }
    pub(super) unsafe fn host_hitbox_sphere(id: i32, part: i32, _: f32, _: f32, _: f32, _: f32) {
        with_mock_host(|h| h.ops.push(format!("hitbox_sphere:{id}:{part}")));
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn host_hitbox_box(
        id: i32,
        part: i32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
    ) {
        with_mock_host(|h| h.ops.push(format!("hitbox_box:{id}:{part}")));
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn host_hitbox_capsule(
        id: i32,
        part: i32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
    ) {
        with_mock_host(|h| h.ops.push(format!("hitbox_capsule:{id}:{part}")));
    }
    pub(super) unsafe fn host_hitbox_clear(id: i32) {
        with_mock_host(|h| h.ops.push(format!("hitbox_clear:{id}")));
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn host_rewind_sweep(
        _: i32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: i32,
        out_ptr: *mut u32,
    ) -> i32 {
        with_mock_host(|h| {
            let Some((kind, rec)) = h.rewind_sweep else {
                return 0;
            };
            unsafe { std::ptr::copy_nonoverlapping(rec.as_ptr(), out_ptr.add(1), 6) };
            kind
        })
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn host_rewind_blast(
        _: i32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: i32,
        _: i32,
        out_ptr: *mut u32,
        max_hits: i32,
    ) -> i32 {
        with_mock_host(|h| {
            let n = h.rewind_blast.len().min(max_hits.max(0) as usize);
            for (i, rec) in h.rewind_blast.iter().take(n).enumerate() {
                unsafe { std::ptr::copy_nonoverlapping(rec.as_ptr(), out_ptr.add(i * 6), 6) };
            }
            n as i32
        })
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn host_wall_box(
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
    ) {
        with_mock_host(|h| h.ops.push("wall_box".into()));
    }
    pub(super) unsafe fn host_wall_sphere(_: f32, _: f32, _: f32, _: f32) {
        with_mock_host(|h| h.ops.push("wall_sphere".into()));
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn host_wall_capsule(
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
    ) {
        with_mock_host(|h| h.ops.push("wall_capsule".into()));
    }
    pub(super) unsafe fn host_wall_clear() {
        with_mock_host(|h| h.ops.push("wall_clear".into()));
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn host_rewind_raycast(
        _: i32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: i32,
        out_ptr: *mut u32,
    ) -> i32 {
        with_mock_host(|h| {
            let Some(rec) = h.rewind_hit else { return 0 };
            unsafe { std::ptr::copy_nonoverlapping(rec.as_ptr(), out_ptr, 6) };
            1
        })
    }
    pub(super) unsafe fn host_register_schema(ptr: *const u8, len: i32) {
        let s = unsafe { slice_str(ptr, len) };
        with_mock_host(|h| h.schemas.push(s));
    }
    pub(super) unsafe fn host_option(
        scope: i32,
        pid: i32,
        kptr: *const u8,
        klen: i32,
        out_ptr: *mut u8,
        max_len: i32,
    ) -> i32 {
        let key = unsafe { slice_str(kptr, klen) };
        with_mock_host(|h| {
            let Some(val) = h.options.get(&(scope, pid, key)) else {
                return -1;
            };
            let bytes = val.as_bytes();
            let n = bytes.len().min(max_len.max(0) as usize);
            if !out_ptr.is_null() && n > 0 {
                unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_ptr, n) };
            }
            bytes.len() as i32
        })
    }
    pub(super) unsafe fn host_webhook(
        req_id: i32,
        eptr: *const u8,
        elen: i32,
        ptr: *const u8,
        len: i32,
    ) -> i32 {
        let ev = unsafe { slice_str(eptr, elen) };
        let data = unsafe { slice_str(ptr, len) };
        with_mock_host(|h| {
            h.webhooks.push((req_id, ev, data));
            i32::from(h.webhook_ok)
        })
    }
    pub(super) unsafe fn host_backend_emit(
        eptr: *const u8,
        elen: i32,
        ptr: *const u8,
        len: i32,
    ) -> i32 {
        let ev = unsafe { slice_str(eptr, elen) };
        let data = unsafe { slice_bytes(ptr, len) };
        with_mock_host(|h| {
            if !h.backend_enabled {
                return -1;
            }
            if let Some(rc) = h.backend_rc {
                return rc;
            }
            if ev.is_empty() || ev.starts_with("room.") || ev.starts_with("backend.") {
                return 0;
            }
            if ev.len() > engine_constants::wasm::MAX_BACKEND_EVENT
                || data.len() > engine_constants::wasm::MAX_BACKEND_DATA
            {
                return -3;
            }
            h.backend_emits.push((ev, data));
            1
        })
    }
    pub(super) unsafe fn host_backend_connected() -> i32 {
        with_mock_host(|h| i32::from(h.backend_connected))
    }
    pub(super) unsafe fn host_allow_reconnection(pid: i32, secs: i32) {
        with_mock_host(|h| h.reconnections.push((pid, secs)));
    }
    pub(super) unsafe fn host_physics_position(_: i32, out_ptr: *mut f32) -> i32 {
        with_mock_host(|h| {
            let Some(p) = h.physics_pos else { return 0 };
            unsafe { std::ptr::copy_nonoverlapping(p.as_ptr(), out_ptr, 2) };
            1
        })
    }
    pub(super) unsafe fn host_physics3d_position(_: i32, out_ptr: *mut f32) -> i32 {
        with_mock_host(|h| {
            let Some(p) = h.physics3d_pos else { return 0 };
            unsafe { std::ptr::copy_nonoverlapping(p.as_ptr(), out_ptr, 3) };
            1
        })
    }
    pub(super) unsafe fn host_voice_set_position(pid: i32, x: f32, y: f32, z: f32) {
        with_mock_host(|h| h.ops.push(format!("voice_pos:{pid}:{x}:{y}:{z}")));
    }
    pub(super) unsafe fn host_voice_set_mute(pid: i32, m: i32) {
        with_mock_host(|h| h.ops.push(format!("voice_mute:{pid}:{m}")));
    }
    pub(super) unsafe fn host_voice_set_deafened(pid: i32, d: i32) {
        with_mock_host(|h| h.ops.push(format!("voice_deaf:{pid}:{d}")));
    }
    pub(super) unsafe fn host_voice_set_peer_mute(l: i32, s: i32, m: i32) {
        with_mock_host(|h| h.ops.push(format!("voice_peer_mute:{l}:{s}:{m}")));
    }
    pub(super) unsafe fn host_auth_error(pid: i32, code: i32, ptr: *const u8, len: i32) {
        let msg = unsafe { slice_str(ptr, len) };
        with_mock_host(|h| h.auth_errors.push((pid, code, msg)));
    }
}

#[cfg(all(not(target_arch = "wasm32"), test))]
pub(crate) use stubs::{reset_mock_host, with_mock_host};

#[cfg(not(target_arch = "wasm32"))]
use stubs::*;

#[inline]
pub fn send_to(player_id: i32, reliable: bool, data: &[u8]) {
    unsafe { host_send_to(player_id, i32::from(reliable), data.as_ptr(), data.len() as i32) };
}

#[inline]
pub fn broadcast(reliable: bool, data: &[u8]) {
    unsafe { host_broadcast(i32::from(reliable), data.as_ptr(), data.len() as i32) };
}

#[inline]
pub fn host_send_delta(data: &[u8]) {
    broadcast(false, data);
}

#[inline]
pub fn send_msg(player_id: i32, kind: &str, data: &[u8]) {
    let k = kind.as_bytes();
    unsafe {
        host_send_msg(
            player_id,
            k.as_ptr(),
            k.len() as i32,
            data.as_ptr(),
            data.len() as i32,
        );
    }
}

#[inline]
pub fn emit_msg(kind: &str, data: &[u8]) {
    let k = kind.as_bytes();
    unsafe { host_emit_msg(k.as_ptr(), k.len() as i32, data.as_ptr(), data.len() as i32) };
}

#[inline]
pub fn emit_msg_except(except_player_id: i32, kind: &str, data: &[u8]) {
    let k = kind.as_bytes();
    unsafe {
        host_emit_msg_except(
            except_player_id,
            k.as_ptr(),
            k.len() as i32,
            data.as_ptr(),
            data.len() as i32,
        )
    };
}

#[inline]
pub fn sync_state(reliable: bool, data: &[u8]) {
    unsafe { host_sync_state(i32::from(reliable), data.as_ptr(), data.len() as i32) };
}

#[inline]
pub fn sync_timed(player_id: i32, s_now_ms: u32, input_seq: u32, reliable: bool, data: &[u8]) {
    unsafe {
        host_sync_timed(
            player_id,
            s_now_ms,
            input_seq,
            i32::from(reliable),
            data.as_ptr(),
            data.len() as i32,
        );
    }
}

#[inline]
pub fn host_random_u32() -> u32 {
    unsafe { raw_random_u32() }
}

#[inline]
pub fn abi_version() -> u32 {
    unsafe { host_abi_version() }
}

pub fn room_id() -> String {
    let mut buf = vec![0u8; 128];
    loop {
        let len = unsafe { host_room_id(buf.as_mut_ptr(), buf.len() as i32) };
        let Ok(len) = usize::try_from(len) else {
            return String::new();
        };
        if len <= buf.len() {
            buf.truncate(len);
            return String::from_utf8_lossy(&buf).into_owned();
        }
        buf.resize(len, 0);
    }
}

#[inline]
pub fn kick_player(player_id: i32) {
    unsafe { host_kick_player(player_id) };
}

#[inline]
pub fn finish_match(winner_id: i32) {
    unsafe { host_finish_match(winner_id) };
}

#[inline]
pub fn spatial_upsert(entity_id: i32, x: f32, y: f32) {
    unsafe { host_spatial_upsert(entity_id, x, y) };
}

#[inline]
pub fn spatial_remove(entity_id: i32) {
    unsafe { host_spatial_remove(entity_id) };
}

#[inline]
pub fn spatial_nearest_count(x: f32, y: f32, radius: f32) -> i32 {
    unsafe { host_spatial_query(x, y, radius, std::ptr::null_mut(), 0) }
}

#[inline]
pub fn spatial3d_upsert(entity_id: i32, x: f32, y: f32, z: f32) {
    unsafe { host_spatial3d_upsert(entity_id, x, y, z) };
}

#[inline]
pub fn spatial3d_remove(entity_id: i32) {
    unsafe { host_spatial3d_remove(entity_id) };
}

#[inline]
pub fn spatial3d_nearest_count(x: f32, y: f32, z: f32, radius: f32) -> i32 {
    unsafe { host_spatial3d_query(x, y, z, radius, std::ptr::null_mut(), 0) }
}

#[inline]
pub fn physics_spawn_body(entity_id: i32, kind: i32, x: f32, y: f32, radius: f32) -> bool {
    unsafe { host_physics_spawn_body(entity_id, kind, x, y, radius) != 0 }
}

#[inline]
pub fn physics_step(dt: f32) {
    unsafe { host_physics_step(dt) };
}

#[inline]
pub fn physics_raycast(ox: f32, oy: f32, dx: f32, dy: f32, max_toi: f32) -> RayHit {
    let mut out = [0u8; 8];
    if unsafe { host_physics_raycast(ox, oy, dx, dy, max_toi, out.as_mut_ptr()) } == 0 {
        return RayHit::default();
    }
    RayHit {
        hit: true,
        entity_id: i32::from_le_bytes([out[0], out[1], out[2], out[3]]),
        toi: f32::from_le_bytes([out[4], out[5], out[6], out[7]]),
    }
}

#[inline]
pub fn physics3d_spawn_body(
    entity_id: i32,
    kind: i32,
    x: f32,
    y: f32,
    z: f32,
    radius: f32,
) -> bool {
    unsafe { host_physics3d_spawn_body(entity_id, kind, x, y, z, radius) != 0 }
}

#[inline]
pub fn physics3d_step(dt: f32) {
    unsafe { host_physics3d_step(dt) };
}

#[inline]
pub fn physics3d_raycast(
    ox: f32,
    oy: f32,
    oz: f32,
    dx: f32,
    dy: f32,
    dz: f32,
    max_toi: f32,
) -> RayHit {
    let mut out = [0u8; 8];
    if unsafe { host_physics3d_raycast(ox, oy, oz, dx, dy, dz, max_toi, out.as_mut_ptr()) } == 0 {
        return RayHit::default();
    }
    RayHit {
        hit: true,
        entity_id: i32::from_le_bytes([out[0], out[1], out[2], out[3]]),
        toi: f32::from_le_bytes([out[4], out[5], out[6], out[7]]),
    }
}

#[inline]
pub fn nav_init_grid(w: i32, h: i32) -> bool {
    unsafe { host_nav_init_grid(w, h) != 0 }
}

#[inline]
pub fn nav_set_blocked(x: i32, y: i32, blocked: bool) {
    unsafe { host_nav_set_blocked(x, y, i32::from(blocked)) };
}

pub fn nav_find_path_into(sx: i32, sy: i32, gx: i32, gy: i32, out: &mut Vec<i32>) {
    out.clear();
    out.resize(256, 0);
    let pts = unsafe { host_nav_find_path(sx, sy, gx, gy, out.as_mut_ptr(), 128) };
    if pts <= 0 {
        out.clear();
    } else {
        out.truncate((pts as usize) * 2);
    }
}

pub fn nav_find_path(sx: i32, sy: i32, gx: i32, gy: i32) -> Vec<i32> {
    let mut buf = Vec::new();
    nav_find_path_into(sx, sy, gx, gy, &mut buf);
    buf
}

#[inline]
pub fn clock_ticks() -> i32 {
    unsafe { host_clock_ticks() }
}

#[inline]
pub fn clock_ms() -> f64 {
    unsafe { host_clock_ms() }
}

#[inline]
pub fn set_metadata(json: &str) {
    unsafe { host_set_metadata(json.as_ptr(), json.len() as i32) };
}

#[inline]
pub fn set_private(private: bool) {
    unsafe { host_set_private(i32::from(private)) };
}

#[inline]
pub fn set_unlisted(unlisted: bool) {
    unsafe { host_set_unlisted(i32::from(unlisted)) };
}

#[inline]
pub fn set_locked(locked: bool) {
    unsafe { host_set_locked(i32::from(locked)) };
}

#[inline]
pub fn set_max_clients(max_clients: i32) {
    unsafe { host_set_max_clients(max_clients) };
}

#[inline]
pub fn interest_set(entity_id: i32, x: f32, y: f32) {
    unsafe { host_interest_set(entity_id, x, y) };
}

#[inline]
pub fn interest_observe(player_id: i32, x: f32, y: f32, radius: f32) {
    unsafe { host_interest_observe(player_id, x, y, radius) };
}

#[inline]
pub fn interest_budget(bytes: i32) {
    unsafe { host_interest_budget(bytes) };
}

#[inline]
pub fn view_add(player_id: i32, entity_id: i32) {
    unsafe { host_view_add(player_id, entity_id) };
}

#[inline]
pub fn view_remove(player_id: i32, entity_id: i32) {
    unsafe { host_view_remove(player_id, entity_id) };
}

#[inline]
#[must_use]
pub fn view_has(player_id: i32, entity_id: i32) -> bool {
    unsafe { host_view_has(player_id, entity_id) != 0 }
}

#[inline]
pub fn client_rtt(player_id: i32) -> f32 {
    unsafe { host_client_rtt(player_id) }
}

#[inline]
pub fn client_jitter(player_id: i32) -> f32 {
    unsafe { host_client_jitter(player_id) }
}

#[inline]
pub fn set_view_delay(player_id: i32, delay_ms: f32) {
    unsafe { host_set_view_delay(player_id, delay_ms) };
}

#[inline]
pub fn rewind_record(entity_id: i32, pos: glam::Vec3) {
    unsafe { host_rewind_record(entity_id, pos.x, pos.y, pos.z) };
}

#[inline]
pub fn rewind_sample(entity_id: i32, target_tick: f32) -> Option<glam::Vec3> {
    let mut out = [0.0f32; 3];
    if unsafe { host_rewind_sample(entity_id, target_tick, out.as_mut_ptr()) } != 0 {
        Some(glam::Vec3::from_array(out))
    } else {
        None
    }
}

#[inline]
pub fn rewind_at_rtt(entity_id: i32, player_id: i32, tick_rate: f32) -> Option<glam::Vec3> {
    let mut out = [0.0f32; 3];
    if unsafe { host_rewind_at_rtt(entity_id, player_id, tick_rate, out.as_mut_ptr()) } != 0 {
        Some(glam::Vec3::from_array(out))
    } else {
        None
    }
}

#[inline]
pub fn rewind_remove(entity_id: i32) {
    unsafe { host_rewind_remove(entity_id) };
}

/// A shape rays can hit, in the entity's own space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HitShape {
    Sphere { center: glam::Vec3, radius: f32 },
    /// Aligned with the entity's axes.
    Box { center: glam::Vec3, half: glam::Vec3 },
    /// Everything within `radius` of the segment from `a` to `b`.
    Capsule { a: glam::Vec3, b: glam::Vec3, radius: f32 },
}

/// What a rewound ray struck.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RewindHit {
    pub entity_id: i32,
    pub part: i32,
    pub distance: f32,
    pub point: glam::Vec3,
}

#[inline]
pub fn rewind_record_pose(entity_id: i32, position: glam::Vec3, rotation: glam::Quat) {
    unsafe {
        host_rewind_record_pose(
            entity_id,
            position.x,
            position.y,
            position.z,
            rotation.x,
            rotation.y,
            rotation.z,
            rotation.w,
        )
    };
}

#[inline]
pub fn add_hitbox(entity_id: i32, part: i32, shape: HitShape) {
    unsafe {
        match shape {
            HitShape::Sphere { center, radius } => {
                host_hitbox_sphere(entity_id, part, center.x, center.y, center.z, radius)
            }
            HitShape::Box { center, half } => host_hitbox_box(
                entity_id, part, center.x, center.y, center.z, half.x, half.y, half.z,
            ),
            HitShape::Capsule { a, b, radius } => {
                host_hitbox_capsule(entity_id, part, a.x, a.y, a.z, b.x, b.y, b.z, radius)
            }
        }
    }
}

#[inline]
pub fn clear_hitboxes(entity_id: i32) {
    unsafe { host_hitbox_clear(entity_id) };
}

/// The nearest hit with every entity where `shooter` saw it (`0`: where it is
/// now), passing through entity `ignore`.
pub fn rewind_raycast(
    shooter: i32,
    origin: glam::Vec3,
    direction: glam::Vec3,
    max_distance: f32,
    ignore: i32,
) -> Option<RewindHit> {
    let mut out = [0u32; 6];
    let hit = unsafe {
        host_rewind_raycast(
            shooter,
            origin.x,
            origin.y,
            origin.z,
            direction.x,
            direction.y,
            direction.z,
            max_distance,
            ignore,
            out.as_mut_ptr(),
        )
    };
    (hit != 0).then(|| RewindHit {
        entity_id: out[0] as i32,
        part: out[1] as i32,
        distance: f32::from_bits(out[2]),
        point: glam::Vec3::new(
            f32::from_bits(out[3]),
            f32::from_bits(out[4]),
            f32::from_bits(out[5]),
        ),
    })
}

/// What a swept ray or ball met first.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Impact {
    Entity(RewindHit),
    /// The distance travelled and where the ray, or the ball's centre, then is.
    Wall { distance: f32, point: glam::Vec3 },
}

fn hit_from(record: &[u32]) -> RewindHit {
    RewindHit {
        entity_id: record[0] as i32,
        part: record[1] as i32,
        distance: f32::from_bits(record[2]),
        point: glam::Vec3::new(
            f32::from_bits(record[3]),
            f32::from_bits(record[4]),
            f32::from_bits(record[5]),
        ),
    }
}

/// [`rewind_raycast`] with a ball of `radius` (`0` for a ray), also saying when a
/// wall came first. For a projectile, call it each tick over the step it takes,
/// with shooter `0`.
pub fn rewind_sweep(
    shooter: i32,
    origin: glam::Vec3,
    direction: glam::Vec3,
    max_distance: f32,
    radius: f32,
    ignore: i32,
) -> Option<Impact> {
    let mut out = [0u32; 7];
    let kind = unsafe {
        host_rewind_sweep(
            shooter,
            origin.x,
            origin.y,
            origin.z,
            direction.x,
            direction.y,
            direction.z,
            max_distance,
            radius,
            ignore,
            out.as_mut_ptr(),
        )
    };
    let hit = hit_from(&out[1..]);
    match kind {
        1 => Some(Impact::Entity(hit)),
        2 => Some(Impact::Wall {
            distance: hit.distance,
            point: hit.point,
        }),
        _ => None,
    }
}

/// Most entities one [`rewind_blast`] reports.
pub use engine_constants::sdk::MAX_BLAST_HITS;

/// Everything within `radius` of `center`, nearest first, with every entity where
/// `shooter` saw it (`0`: where it is now). With `walls_shield`, parts behind a
/// wall are spared.
pub fn rewind_blast(
    shooter: i32,
    center: glam::Vec3,
    radius: f32,
    ignore: i32,
    walls_shield: bool,
) -> Vec<RewindHit> {
    let mut out = vec![0u32; MAX_BLAST_HITS * 6];
    let count = unsafe {
        host_rewind_blast(
            shooter,
            center.x,
            center.y,
            center.z,
            radius,
            ignore,
            walls_shield as i32,
            out.as_mut_ptr(),
            MAX_BLAST_HITS as i32,
        )
    };
    let count = usize::try_from(count).unwrap_or(0).min(MAX_BLAST_HITS);
    let records = out.as_chunks::<6>().0.iter();
    records.take(count).map(|record| hit_from(record)).collect()
}

/// A wall that stops rays, projectiles and blasts, placed in the world. A box is
/// turned by `rotation` (a quaternion) about its centre; other shapes ignore it.
pub fn add_wall(shape: HitShape, rotation: glam::Quat) {
    unsafe {
        match shape {
            HitShape::Sphere { center, radius } => {
                host_wall_sphere(center.x, center.y, center.z, radius)
            }
            HitShape::Box { center, half } => host_wall_box(
                center.x, center.y, center.z, half.x, half.y, half.z, rotation.x, rotation.y,
                rotation.z, rotation.w,
            ),
            HitShape::Capsule { a, b, radius } => {
                host_wall_capsule(a.x, a.y, a.z, b.x, b.y, b.z, radius)
            }
        }
    }
}

pub fn clear_walls() {
    unsafe { host_wall_clear() };
}

#[inline]
pub fn voice_set_position(player_id: i32, x: f32, y: f32, z: f32) {
    unsafe { host_voice_set_position(player_id, x, y, z) };
}

#[inline]
pub fn voice_set_mute(player_id: i32, muted: bool) {
    unsafe { host_voice_set_mute(player_id, muted as i32) };
}

#[inline]
pub fn voice_set_deafened(player_id: i32, deafened: bool) {
    unsafe { host_voice_set_deafened(player_id, deafened as i32) };
}

#[inline]
pub fn voice_set_peer_mute(listener_id: i32, speaker_id: i32, muted: bool) {
    unsafe { host_voice_set_peer_mute(listener_id, speaker_id, muted as i32) };
}

/// Publish the schema descriptor (`id:kind:name,...`) sent to joining clients.
pub fn register_schema(descriptor: &str) {
    unsafe { host_register_schema(descriptor.as_ptr(), descriptor.len() as i32) };
}

/// Hold a dropped player's seat for `seconds` (call from `on_drop`).
#[inline]
pub fn allow_reconnection(player_id: i32, seconds: i32) {
    unsafe { host_allow_reconnection(player_id, seconds) };
}

/// Authoritative position of a 2D physics body.
#[inline]
pub fn physics_position(entity_id: i32) -> Option<[f32; 2]> {
    let mut out = [0.0f32; 2];
    (unsafe { host_physics_position(entity_id, out.as_mut_ptr()) } != 0).then_some(out)
}

/// Authoritative position of a 3D physics body.
#[inline]
pub fn physics3d_position(entity_id: i32) -> Option<[f32; 3]> {
    let mut out = [0.0f32; 3];
    (unsafe { host_physics3d_position(entity_id, out.as_mut_ptr()) } != 0).then_some(out)
}

/// Which object [`option`] reads.
#[derive(Debug, Clone, Copy)]
pub enum OptionScope {
    /// Room creation options.
    Room = 0,
    /// A player's join options.
    Join = 1,
    /// A player's verified identity claims.
    Auth = 2,
}

/// One value as text (an empty `key` returns the whole object as JSON).
pub fn option(scope: OptionScope, player_id: i32, key: &str) -> Option<String> {
    let mut buf = vec![0u8; 256];
    loop {
        let len = unsafe {
            host_option(
                scope as i32,
                player_id,
                key.as_ptr(),
                key.len() as i32,
                buf.as_mut_ptr(),
                buf.len() as i32,
            )
        };
        let len = usize::try_from(len).ok()?;
        if len <= buf.len() {
            buf.truncate(len);
            return String::from_utf8(buf).ok();
        }
        buf.resize(len, 0);
    }
}

/// Send `data` (JSON or text) to the backend webhook. The reply reaches
/// `GameRoom::on_webhook` with the same `request_id`. `false` if refused.
pub fn webhook(request_id: i32, event: &str, data: &str) -> bool {
    unsafe {
        host_webhook(
            request_id,
            event.as_ptr(),
            event.len() as i32,
            data.as_ptr(),
            data.len() as i32,
        ) != 0
    }
}

/// Queue a backend WebSocket event with pre-encoded payload bytes.
pub fn backend_emit_bytes(event: &str, data: &[u8]) -> Result<(), crate::ctx::EmitError> {
    let rc = unsafe {
        host_backend_emit(
            event.as_ptr(),
            event.len() as i32,
            data.as_ptr(),
            data.len() as i32,
        )
    };
    match rc {
        1 => Ok(()),
        -1 => Err(crate::ctx::EmitError::Disabled),
        -2 => Err(crate::ctx::EmitError::QueueFull),
        -3 => Err(crate::ctx::EmitError::TooLarge),
        _ => Err(crate::ctx::EmitError::BadEvent),
    }
}

/// True while the host reports the backend WebSocket as connected.
pub fn backend_connected() -> bool {
    unsafe { host_backend_connected() != 0 }
}

/// Report a structured [`AuthError`](crate::AuthError) from `#[game_room]`'s `on_auth` wrapper.
#[doc(hidden)]
#[inline]
pub fn report_auth_error(player_id: i32, code: i32, message: &str) {
    let bytes = message.as_bytes();
    unsafe { host_auth_error(player_id, code, bytes.as_ptr(), bytes.len() as i32) };
}

/// Reclaim a guest buffer previously allocated by the WASM `alloc` export.
///
/// # Safety
/// `ptr` and `len` must originate from a matching `alloc(len)` call and not be aliased.
#[doc(hidden)]
#[inline]
pub unsafe fn take_guest_buf(ptr: i32, len: i32) -> Vec<u8> {
    if ptr != 0 && len > 0 {
        unsafe { Vec::from_raw_parts(ptr as *mut u8, len as usize, len as usize) }
    } else {
        Vec::new()
    }
}
