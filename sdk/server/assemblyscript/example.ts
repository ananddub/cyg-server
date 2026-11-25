// @ts-nocheck — Colyseus v5-style AssemblyScript Room
import { Client, MapSchema, Messages, Reader, Room, Schema, schema, t } from "./cyg";

const Player = schema({
  x: t.number().default(0).unreliable(),
  y: t.number().default(0).unreliable(),
  hp: t.int32().default(100),
});

const MyRoomState = schema({
  players: t.map(Player),
});

class MoveMsg {
  x: f32 = 0;
  y: f32 = 0;
}

export class MyRoom extends Room {
  maxClients: i32 = 4;
  state: MyRoomState = new MyRoomState();

  messages: Messages = {
    move: (client: Client, message: MoveMsg) => {
      const player = this.state.players.get(client.sessionId);
      if (!player) { return; }

      player.x = message.x;
      player.y = message.y;
      this.ctx.spatial.upsert(client, player.x, player.y);
    },
  };

  onJoin(client: Client): void {
    this.state.players.set(client.sessionId, new Player());
    this.broadcast("chat", `${client.sessionId} joined.`);
  }

  onInput(client: Client, msg: Reader): void {
    if (msg.remaining < 8) { return; }
    const player = this.state.players.get(client.sessionId);
    if (!player) { return; }

    player.x += msg.f32();
    player.y += msg.f32();
    this.ctx.spatial.upsert(client, player.x, player.y);
  }

  onTick(_tick: i32, dt: f32): void {
    this.ctx.physics.step(dt);
  }

  onLeave(client: Client): void {
    this.ctx.spatial.remove(client);
    this.state.players.delete(client.sessionId);
    this.broadcast("chat", `${client.sessionId} left.`);
  }
}
