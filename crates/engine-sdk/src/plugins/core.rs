//! Composable room plugin system (`RoomPlugin` + `PluginSet`).

use crate::{Client, RoomContext};

/// Reusable modular plugin that hooks into a [`crate::GameRoom`]'s lifecycle.
pub trait RoomPlugin: 'static {
    fn on_create(&mut self, _ctx: &RoomContext) {}
    fn on_join(&mut self, _ctx: &RoomContext, _client: Client) {}
    fn on_tick(&mut self, _ctx: &RoomContext, _tick: i32, _dt: f32) {}
    /// Return `true` if this plugin consumed the message and it should not reach `GameRoom::on_message`.
    fn on_message(
        &mut self,
        _ctx: &RoomContext,
        _client: Client,
        _msg_type: &str,
        _payload: &[u8],
    ) -> bool {
        false
    }
    fn on_leave(&mut self, _ctx: &RoomContext, _client: Client) {}
    fn on_dispose(&mut self, _ctx: &RoomContext) {}
}

/// Ordered collection of [`RoomPlugin`]s attached to a room.
#[derive(Default)]
pub struct PluginSet {
    plugins: Vec<Box<dyn RoomPlugin>>,
}

impl PluginSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add<P: RoomPlugin>(&mut self, plugin: P) {
        self.plugins.push(Box::new(plugin));
    }

    pub fn len(&self) -> usize {
        self.plugins.len()
    }

    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }

    pub fn dispatch_create(&mut self, ctx: &RoomContext) {
        for p in &mut self.plugins {
            p.on_create(ctx);
        }
    }

    pub fn dispatch_join(&mut self, ctx: &RoomContext, client: Client) {
        for p in &mut self.plugins {
            p.on_join(ctx, client);
        }
    }

    pub fn dispatch_tick(&mut self, ctx: &RoomContext, tick: i32, dt: f32) {
        for p in &mut self.plugins {
            p.on_tick(ctx, tick, dt);
        }
    }

    /// Returns `true` if any plugin consumed the message.
    pub fn dispatch_message(
        &mut self,
        ctx: &RoomContext,
        client: Client,
        msg_type: &str,
        payload: &[u8],
    ) -> bool {
        for p in &mut self.plugins {
            if p.on_message(ctx, client, msg_type, payload) {
                return true;
            }
        }
        false
    }

    pub fn dispatch_leave(&mut self, ctx: &RoomContext, client: Client) {
        for p in &mut self.plugins {
            p.on_leave(ctx, client);
        }
    }

    pub fn dispatch_dispose(&mut self, ctx: &RoomContext) {
        for p in &mut self.plugins {
            p.on_dispose(ctx);
        }
    }
}
