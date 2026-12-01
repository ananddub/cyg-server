use crate::abi::{
    client_jitter, client_rtt, clock_ms, clock_ticks, finish_match, host_random_u32, kick_player,
    rewind_at_rtt, rewind_pose_at_rtt, rewind_record, rewind_remove, rewind_sample, room_id, set_view_delay,
};
use crate::abi::{
    HitShape, Impact, RewindHit, add_hitbox, add_wall, clear_hitboxes, clear_walls,
    rewind_blast, rewind_raycast, rewind_record_pose, rewind_sweep,
};
use crate::ctx::{
    BackendCtx, InterestCtx, NavCtx, NetCtx, Physics2dCtx, Physics3dCtx, Spatial2dCtx,
    Spatial3dCtx, VoiceCtx,
};

#[derive(Debug, Clone, Copy, Default)]
pub struct RoomContext;

impl RoomContext {
    #[inline]
    pub fn net(&self) -> NetCtx {
        NetCtx
    }

    #[inline]
    pub fn backend(&self) -> BackendCtx {
        BackendCtx
    }

    /// Wrap `player_id` into a [`crate::Client`] handle with JWT auth, options, RTT, and messaging.
    #[inline]
    pub fn client(&self, player_id: i32) -> crate::Client {
        crate::Client::new(player_id)
    }

    /// Flush a [`crate::Syncable`] (`StateTracker` / `MapTracker`) to the room.
    #[inline]
    pub fn sync(&self, tracker: &mut impl crate::Syncable) -> bool {
        tracker.flush_to(&self.net())
    }

    /// Broadcast a `#[derive(CygMessage)]` event to all connected clients.
    #[inline]
    pub fn emit<M: crate::CygMessage>(&self, event: &M) {
        M::register();
        self.net()
            .emit(event.event_name(), &event.encode_event_json());
    }

    /// Broadcast a `#[derive(CygMessage)]` event to all connected clients.
    #[inline]
    pub fn broadcast<M: crate::CygMessage>(&self, event: &M) {
        self.emit(event);
    }

    /// Broadcast a `#[derive(CygMessage)]` event to all connected clients except `except`.
    #[inline]
    pub fn broadcast_except<M: crate::CygMessage>(&self, except: crate::Client, event: &M) {
        self.net().broadcast_except(except, event);
    }

    /// Room's deterministic timer clock (`set_timeout` / `set_interval` / `after` / `every`).
    #[inline]
    pub fn clock(&self) -> crate::clock::ClockCtx {
        crate::clock::ClockCtx
    }

    #[inline]
    pub fn s2d(&self) -> Spatial2dCtx {
        Spatial2dCtx
    }

    #[inline]
    pub fn spatial2d(&self) -> Spatial2dCtx {
        Spatial2dCtx
    }

    #[inline]
    pub fn s3d(&self) -> Spatial3dCtx {
        Spatial3dCtx
    }

    #[inline]
    pub fn spatial3d(&self) -> Spatial3dCtx {
        Spatial3dCtx
    }

    #[inline]
    pub fn interest(&self) -> InterestCtx {
        InterestCtx
    }

    #[inline]
    pub fn p2d(&self) -> Physics2dCtx {
        Physics2dCtx
    }

    #[inline]
    pub fn physics2d(&self) -> Physics2dCtx {
        Physics2dCtx
    }

    #[inline]
    pub fn p3d(&self) -> Physics3dCtx {
        Physics3dCtx
    }

    #[inline]
    pub fn physics3d(&self) -> Physics3dCtx {
        Physics3dCtx
    }

    #[inline]
    pub fn nav(&self) -> NavCtx {
        NavCtx
    }

    #[inline]
    pub fn voice(&self) -> VoiceCtx {
        VoiceCtx
    }

    #[inline]
    pub fn id(&self) -> String {
        room_id()
    }

    #[inline]
    pub fn kick(&self, pid: i32) {
        kick_player(pid);
    }

    /// A room creation option.
    #[inline]
    pub fn option(&self, key: &str) -> Option<String> {
        crate::abi::option(crate::abi::OptionScope::Room, 0, key)
    }

    /// An option the player sent to matchmaking.
    #[inline]
    pub fn join_option(&self, pid: i32, key: &str) -> Option<String> {
        crate::abi::option(crate::abi::OptionScope::Join, pid, key)
    }

    /// A claim of the player's verified identity token.
    #[inline]
    pub fn auth_claim(&self, pid: i32, key: &str) -> Option<String> {
        crate::abi::option(crate::abi::OptionScope::Auth, pid, key)
    }

    /// See [`crate::abi::webhook`].
    #[inline]
    pub fn webhook(&self, request_id: i32, event: &str, data: &str) -> bool {
        crate::abi::webhook(request_id, event, data)
    }

    /// Hold a dropped player's seat for `seconds` (call from `on_drop`).
    #[inline]
    pub fn allow_reconnection(&self, pid: i32, seconds: i32) {
        crate::abi::allow_reconnection(pid, seconds);
    }

    /// Update the room's matchmaking metadata JSON (Colyseus `this.setMetadata(...)`).
    #[inline]
    pub fn set_metadata(&self, json: &str) {
        crate::abi::set_metadata(json);
    }

    /// Serialize `val` as JSON and update the room's matchmaking metadata.
    #[inline]
    pub fn set_metadata_typed<T: serde::Serialize>(&self, val: &T) {
        if let Ok(json) = serde_json::to_string(val) {
            crate::abi::set_metadata(&json);
        }
    }

    /// Mark the room as private/unlisted for matchmaking (`this.setPrivate(...)`).
    #[inline]
    pub fn set_private(&self, private: bool) {
        crate::abi::set_private(private);
    }

    /// Hide or show the room in public room listings.
    #[inline]
    pub fn set_unlisted(&self, unlisted: bool) {
        crate::abi::set_unlisted(unlisted);
    }

    /// Lock the room so no new players can join (`this.lock()`).
    #[inline]
    pub fn lock(&self) {
        crate::abi::set_locked(true);
    }

    /// Unlock the room so new players can join (`this.unlock()`).
    #[inline]
    pub fn unlock(&self) {
        crate::abi::set_locked(false);
    }

    /// Set the room's locked state.
    #[inline]
    pub fn set_locked(&self, locked: bool) {
        crate::abi::set_locked(locked);
    }

    /// Dynamically adjust `maxClients` for this room.
    #[inline]
    pub fn set_max_clients(&self, max_clients: i32) {
        crate::abi::set_max_clients(max_clients);
    }

    /// Grant `client` visibility to a host-tracked entity (`host_view_add`, Colyseus `client.view.add(entity)`).
    #[inline]
    pub fn view_add(&self, client: crate::Client, entity_id: i32) {
        crate::abi::view_add(client.id(), entity_id);
    }

    /// Revoke `client` visibility to a host-tracked entity (`host_view_remove`, Colyseus `client.view.remove(entity)`).
    #[inline]
    pub fn view_remove(&self, client: crate::Client, entity_id: i32) {
        crate::abi::view_remove(client.id(), entity_id);
    }

    /// Check whether `client` can currently see a host-tracked entity (`host_view_has`).
    #[inline]
    #[must_use]
    pub fn view_has(&self, client: crate::Client, entity_id: i32) -> bool {
        crate::abi::view_has(client.id(), entity_id)
    }

    #[inline]
    pub fn win(&self, pid: i32) {
        finish_match(pid);
    }

    #[inline]
    pub fn rand(&self) -> u32 {
        host_random_u32()
    }

    #[inline]
    pub fn clock_ticks(&self) -> i32 {
        clock_ticks()
    }

    #[inline]
    pub fn clock_ms(&self) -> f64 {
        clock_ms()
    }

    #[inline]
    pub fn rtt(&self, pid: i32) -> f32 {
        client_rtt(pid)
    }

    #[inline]
    pub fn jitter(&self, pid: i32) -> f32 {
        client_jitter(pid)
    }

    /// How far behind the server this player draws others (their interpolation
    /// delay), which [`Self::rewind_at_rtt`] adds to their round trip.
    #[inline]
    pub fn set_view_delay(&self, pid: i32, delay_ms: f32) {
        set_view_delay(pid, delay_ms);
    }

    /// Record a position and orientation (`glam::Quat`) for this tick.
    #[inline]
    pub fn rewind_record_pose(&self, entity_id: i32, position: glam::Vec3, rotation: glam::Quat) {
        rewind_record_pose(entity_id, position, rotation);
    }

    /// Give a recorded entity a shape that [`Self::rewind_raycast`] can hit.
    #[inline]
    pub fn add_hitbox(&self, entity_id: i32, part: i32, shape: HitShape) {
        add_hitbox(entity_id, part, shape);
    }

    #[inline]
    pub fn clear_hitboxes(&self, entity_id: i32) {
        clear_hitboxes(entity_id);
    }

    /// The nearest hit with every entity where `shooter` saw it (`0`: where it
    /// is now), passing through entity `ignore`.
    #[inline]
    pub fn rewind_raycast(
        &self,
        shooter: i32,
        origin: glam::Vec3,
        direction: glam::Vec3,
        max_distance: f32,
        ignore: i32,
    ) -> Option<RewindHit> {
        rewind_raycast(shooter, origin, direction, max_distance, ignore)
    }

    /// [`Self::rewind_raycast`] with a ball of `radius`, also saying when a wall
    /// came first; use it each tick for a projectile (shooter `0`).
    #[inline]
    pub fn rewind_sweep(
        &self,
        shooter: i32,
        origin: glam::Vec3,
        direction: glam::Vec3,
        max_distance: f32,
        radius: f32,
        ignore: i32,
    ) -> Option<Impact> {
        rewind_sweep(shooter, origin, direction, max_distance, radius, ignore)
    }

    /// Everything an explosion reaches, nearest first.
    #[inline]
    pub fn rewind_blast(
        &self,
        shooter: i32,
        center: glam::Vec3,
        radius: f32,
        ignore: i32,
        walls_shield: bool,
    ) -> Vec<RewindHit> {
        rewind_blast(shooter, center, radius, ignore, walls_shield)
    }

    /// Part of the world that stops rays, projectiles and blasts.
    #[inline]
    pub fn add_wall(&self, shape: HitShape, rotation: glam::Quat) {
        add_wall(shape, rotation);
    }

    #[inline]
    pub fn clear_walls(&self) {
        clear_walls();
    }

    #[inline]
    pub fn rewind_record(&self, entity_id: i32, pos: glam::Vec3) {
        rewind_record(entity_id, pos);
    }

    #[inline]
    pub fn rewind_sample(&self, entity_id: i32, target_tick: f32) -> Option<glam::Vec3> {
        rewind_sample(entity_id, target_tick)
    }

    #[inline]
    pub fn rewind_at_rtt(&self, entity_id: i32, pid: i32, tick_rate: f32) -> Option<glam::Vec3> {
        rewind_at_rtt(entity_id, pid, tick_rate)
    }

    /// [`Self::rewind_at_rtt`] with the yaw (radians, about +Y) the entity was facing.
    #[inline]
    pub fn rewind_pose_at_rtt(&self, entity_id: i32, pid: i32, tick_rate: f32) -> Option<(glam::Vec3, f32)> {
        rewind_pose_at_rtt(entity_id, pid, tick_rate)
    }

    #[inline]
    pub fn rewind_remove(&self, entity_id: i32) {
        rewind_remove(entity_id);
    }
}
