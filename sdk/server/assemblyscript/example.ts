// @ts-nocheck — Colyseus-style AssemblyScript Room
import { Client, MapSchema, Room, Schema, type } from "./cyg";

class MoveMsg {
  x: f32 = 0;
  y: f32 = 0;
}

class Player extends Schema {
  @type("f32") x: f32 = 0;
  @type("f32") y: f32 = 0;
  @type("i32", true) hp: i32 = 100;
}

class ArenaState extends Schema {
  players: MapSchema<Player> = new MapSchema<Player>();
}

export class ArenaRoom extends Room {
  state: ArenaState = new ArenaState();

  onCreate(): void {
    this.onMessage("ping", (client, msg) => {
      client.send("pong", msg.bytes());
    });

    this.onMessage("move", (client, msg: MoveMsg) => {
      const player = this.state.players.get(client.sessionId);
      if (player !== null) {
        player.x = msg.x;
        player.y = msg.y;
        this.ctx.spatial.upsert(client, player.x, player.y);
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
