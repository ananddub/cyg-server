// @ts-nocheck — room used by the end-to-end tests in sdk/client/web/e2e.test.mjs
import {
  ArraySchema, Client, MapSchema, Reader, Room, Schema, defineRoom, jsonString, schema, t,
} from "../cyg";

/** The entity id of the shooting range's target. */
const TARGET: i32 = 1000;

const Card = schema({
  value: t.int32(),
});

const Player = schema({
  name: t.string(),
  hand: t.array(Card).view(),
  secret: t.string().view(),
  tags: t.map(t.string()),
  x: t.float32(),
});

const GameState = schema({
  players: t.map(Player),
  log: t.array(t.string()),
  turn: t.int32(),
  pos: t.float32(),
  moved: t.int32(),
});

class GameRoom extends Room {
  state: GameState = new GameState();

  onCreate(): void {
    if (this.option("mode", "none") == "range") {
      this.ctx.rewind.hitSphere(TARGET, 7, 1.5);
    }
    this.setMetadata(`{"mode":${jsonString(this.option("mode", "none"))}}`);
    if (this.option("hidden") == "true") this.setPrivate();

    this.onMessage("deal", (client: Client, msg: Reader, room: Room): void => {
      const player = (room as GameRoom).state.players.get(client.sessionId);
      const card = new Card();
      card.value = player.hand.length + 100;
      player.hand.push(card);
    });
    this.onMessage("discard", (client: Client, msg: Reader, room: Room): void => {
      const player = (room as GameRoom).state.players.get(client.sessionId);
      if (player.hand.length > 0) player.hand.removeAt(0);
    });
    this.onMessage("turn", (client: Client, msg: Reader, room: Room): void => {
      (room as GameRoom).state.turn += 1;
    });
    this.onMessage("hide", (client: Client, msg: Reader, room: Room): void => {
      client.view.remove((room as GameRoom).state.players.get(client.sessionId));
    });
    this.onMessage("reveal", (client: Client, msg: Reader, room: Room): void => {
      client.view.add((room as GameRoom).state.players.get(client.sessionId));
    });
    this.onMessage("go", (client: Client, msg: Reader, room: Room): void => {
      const game = room as GameRoom;
      game.place(client, game.state.players.get(client.sessionId), <f32>msg.bytes()[0] * 10.0);
    });
    this.onMessage("latency", (client: Client, msg: Reader, room: Room): void => {
      client.viewDelay = 50.0;
      client.send("latency", client.rtt.toString());
    });
    this.onMessage("save", (client: Client, msg: Reader, room: Room): void => {
      room.save("best", "42", (r: Room, status: i32, body: string): void => {
        r.broadcast("saved", status.toString() + " " + body);
      });
    });
  }

  /** Put a player on the line, seeing 50 units to either side. */
  place(client: Client, player: Player, x: f32): void {
    player.x = x;
    this.ctx.interest.add(player, x, 0.0);
    this.ctx.interest.observe(client, x, 0.0, 50.0);
  }

  onCommand(client: Client, command: Reader, number: u32): void {
    if (this.option("mode", "none") == "range") {
      // A shot from below at the x the player aimed at.
      const aim = command.f32();
      const hit = this.ctx.rewind.raycast(client, aim, -10.0, 0.0, 0.0, 1.0, 0.0);
      client.send("shot", hit.found ? hit.entityId.toString() + ":" + hit.part.toString() : "miss");
      return;
    }
    // One byte: how far to move.
    const distance = <i32>command.bytes()[0];
    if (this.option("mode", "none") != "predict") {
      this.state.moved += distance;
      return;
    }
    // A wall the client does not know about.
    const player = this.state.players.get(client.sessionId);
    const x = player.x + <f32>distance;
    player.x = x > 30.0 ? <f32>30.0 : x;
  }

  onTick(tick: i32, dt: f32): void {
    // One unit a tick, so a position says when it was.
    const mode = this.option("mode", "none");
    if (mode == "moving" || mode == "range") this.state.pos = <f32>tick;
    if (mode == "range") this.ctx.rewind.recordAngle(TARGET, <f32>tick, 0.0, 0.0);
  }

  onAuth(client: Client): bool {
    return client.option("name") != "forbidden";
  }

  onJoin(client: Client): void {
    const player = new Player();
    player.name = client.auth("sub", client.option("name", "anonymous"));
    player.secret = "secret-" + client.sessionId;
    const card = new Card();
    card.value = client.id * 10;
    player.hand.push(card);
    player.tags.set("team", "blue");
    this.state.players.set(client.sessionId, player);
    client.view.add(player);
    if (this.option("mode", "none") == "aoi") {
      this.place(client, player, <f32>parseInt(client.option("at", "0")) * 10.0);
    }
    this.state.log.push("join " + client.sessionId);
  }

  onDrop(client: Client): void {
    this.allowReconnection(client, 10);
  }

  onLeave(client: Client): void {
    this.state.players.delete(client.sessionId);
    this.state.log.push("leave " + client.sessionId);
    this.request("left", `{"id":${jsonString(client.sessionId)}}`);
  }
}

defineRoom("game", (): Room => new GameRoom());
