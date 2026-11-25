// @ts-nocheck — Colyseus-style AssemblyScript Room
import { Client, MapSchema, Reader, Room, Schema, mountRoom } from "./cyg";

class Player extends Schema {
  @type("f32") x: f32 = 0;
  @type("f32") y: f32 = 0;
  @type("i32", true) hp: i32 = 100;
}

class ArenaState extends Schema {
  players: MapSchema<Player> = new MapSchema<Player>();
}

class ArenaRoom extends Room {
  state: ArenaState = new ArenaState();

  onCreate(): void {
    this.ctx.log.info("ArenaRoom created");

    this.onMessage("ping", (client, msg, _room) => {
      client.send("pong", msg.bytes());
    });

    this.onMessage("move", (client, msg, room) => {
      const self = room as ArenaRoom;
      const player = self.state.players.get(client.sessionId);
      if (player !== null) {
        player.x = msg.f32();
        player.y = msg.f32();
        self.ctx.spatial.upsert(client, player.x, player.y);
      }
    });
  }

  onJoin(client: Client): void {
    this.state.players.set(client.sessionId, new Player());
  }

  onLeave(client: Client): void {
    this.ctx.spatial.remove(client);
    this.state.players.delete(client.sessionId);
  }
}

mountRoom(new ArenaRoom());
export { alloc, on_create, on_join, on_tick, on_input, on_leave, on_dispose } from "./cyg";
