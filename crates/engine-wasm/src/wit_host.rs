//! Typed Wasmtime Component Model (`bindgen!`) host bindings generated from `wit/game.wit`.

use glam::{Vec2, Vec3};
use wasmtime::component::{HasSelf, Linker as ComponentLinker, bindgen};
use wasmtime::error::Result as WasmtimeResult;

use engine_physics::{BodyKind, ColliderShape2D, ColliderShape3D};

use crate::state::{HostState, OutboundDelta};

bindgen!({
    path: "wit/game.wit",
    world: "game-world",
});

fn map_body_kind(kind: i32) -> BodyKind {
    match kind {
        1 => BodyKind::Fixed,
        2 => BodyKind::KinematicVelocity,
        3 => BodyKind::KinematicPosition,
        _ => BodyKind::Dynamic,
    }
}

impl cyg::game::host::Host for HostState {
    fn host_send_delta(&mut self, data: Vec<u8>) {
        self.outbound_deltas.push(OutboundDelta {
            target_player: None,
            reliable: false,
            data,
        });
    }

    fn send_to(&mut self, player_id: i32, reliable: bool, data: Vec<u8>) {
        self.outbound_deltas.push(OutboundDelta {
            target_player: Some(player_id),
            reliable,
            data,
        });
    }

    fn broadcast(&mut self, reliable: bool, data: Vec<u8>) {
        self.outbound_deltas.push(OutboundDelta {
            target_player: None,
            reliable,
            data,
        });
    }

    fn host_random_u32(&mut self) -> u32 {
        self.rng.next_u32()
    }

    fn room_id(&mut self) -> String {
        self.room_id.clone()
    }

    fn kick_player(&mut self, player_id: i32) {
        self.kicked_players.push(player_id);
    }

    fn finish_match(&mut self, winner_id: i32) {
        self.match_winner = Some(winner_id);
    }

    fn spatial_upsert(&mut self, entity_id: i32, x: f32, y: f32) {
        self.spatial2d.upsert(entity_id as u32, [x as f64, y as f64]);
    }

    fn spatial_remove(&mut self, entity_id: i32) {
        self.spatial2d.remove(entity_id as u32);
    }

    fn spatial_nearest_count(&mut self, x: f32, y: f32, radius: f32) -> i32 {
        self.spatial2d
            .query_radius([x as f64, y as f64], radius as f64)
            .len() as i32
    }

    fn spatial3d_upsert(&mut self, entity_id: i32, x: f32, y: f32, z: f32) {
        self.spatial3d
            .upsert(entity_id as u32, [x as f64, y as f64, z as f64]);
    }

    fn spatial3d_remove(&mut self, entity_id: i32) {
        self.spatial3d.remove(entity_id as u32);
    }

    fn spatial3d_nearest_count(&mut self, x: f32, y: f32, z: f32, radius: f32) -> i32 {
        self.spatial3d
            .query_radius([x as f64, y as f64, z as f64], radius as f64)
            .len() as i32
    }

    fn physics_spawn_body(
        &mut self,
        entity_id: i32,
        kind: i32,
        x: f32,
        y: f32,
        radius: f32,
    ) -> bool {
        let shape = ColliderShape2D::Ball {
            radius: radius.max(0.05),
        };
        self.physics2d.spawn_body(
            entity_id as u32,
            map_body_kind(kind),
            Vec2::new(x, y),
            shape,
            false,
        );
        true
    }

    fn physics_step(&mut self, _dt: f32) {
        self.physics2d.step();
    }

    fn physics_raycast(
        &mut self,
        ox: f32,
        oy: f32,
        dx: f32,
        dy: f32,
        max_toi: f32,
    ) -> cyg::game::host::RayHit {
        match self
            .physics2d
            .raycast(Vec2::new(ox, oy), Vec2::new(dx, dy), max_toi, true)
        {
            Some(hit) => cyg::game::host::RayHit {
                hit: true,
                entity_id: hit.entity_id.map(|id| id as i32).unwrap_or(-1),
                toi: hit.toi,
            },
            None => cyg::game::host::RayHit {
                hit: false,
                entity_id: -1,
                toi: 0.0,
            },
        }
    }

    fn physics3d_spawn_body(
        &mut self,
        entity_id: i32,
        kind: i32,
        x: f32,
        y: f32,
        z: f32,
        radius: f32,
    ) -> bool {
        let shape = ColliderShape3D::Ball {
            radius: radius.max(0.05),
        };
        self.physics3d.spawn_body(
            entity_id as u32,
            map_body_kind(kind),
            Vec3::new(x, y, z),
            shape,
            false,
        );
        true
    }

    fn physics3d_step(&mut self, _dt: f32) {
        self.physics3d.step();
    }

    fn physics3d_raycast(
        &mut self,
        ox: f32,
        oy: f32,
        oz: f32,
        dx: f32,
        dy: f32,
        dz: f32,
        max_toi: f32,
    ) -> cyg::game::host::RayHit {
        match self.physics3d.raycast(
            Vec3::new(ox, oy, oz),
            Vec3::new(dx, dy, dz),
            max_toi,
            true,
        ) {
            Some(hit) => cyg::game::host::RayHit {
                hit: true,
                entity_id: hit.entity_id.map(|id| id as i32).unwrap_or(-1),
                toi: hit.toi,
            },
            None => cyg::game::host::RayHit {
                hit: false,
                entity_id: -1,
                toi: 0.0,
            },
        }
    }

    fn nav_find_path(&mut self, sx: i32, sy: i32, gx: i32, gy: i32) -> Vec<i32> {
        let Some(grid) = &self.nav_grid2d else {
            return Vec::new();
        };
        let Some(path) = grid.find_path_8dir((sx, sy), (gx, gy)) else {
            return Vec::new();
        };
        path.into_iter().flat_map(|(x, y)| [x, y]).collect()
    }
}

pub fn register_component_host(linker: &mut ComponentLinker<HostState>) -> WasmtimeResult<()> {
    wasmtime_wasi::p2::add_to_linker_sync(linker)?;
    GameWorld::add_to_linker::<_, HasSelf<HostState>>(linker, |s| s)
}
