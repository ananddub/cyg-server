// End-to-end scenarios of the web SDK against a real server. They run both in Node
// (`e2e.test.mjs`) and in a browser (`testing/index.html`), so nothing here may
// depend on either.
//
// `env` provides: `base` (HTTP URL of the server), `jwtSecret`, `hookSecret`,
// `hooks()` (webhook requests received so far), `clearHooks()`, and
// `canForgePreflight` (whether `fetch` may set the `Origin` header).
import { ArrayView, Client, MapView } from "../cyg.js";

function fail(message) {
  throw new Error(message);
}

const show = (value) => JSON.stringify(value);

export const assert = (condition, message = "assertion failed") => condition || fail(message);
assert.equal = (actual, expected, message) =>
  actual === expected || fail(`${message ?? "not equal"}: ${show(actual)} !== ${show(expected)}`);
assert.deepEqual = (actual, expected, message) =>
  show(actual) === show(expected) ||
  fail(`${message ?? "not deeply equal"}: ${show(actual)} !== ${show(expected)}`);
assert.rejects = async (promise, matches) => {
  try {
    await promise;
  } catch (error) {
    if (matches instanceof RegExp) assert(matches.test(error.message), error.message);
    else assert(matches(error), `unexpected error: ${error.message}`);
    return;
  }
  fail("expected a rejection");
};

export async function until(what, check, timeout = 5000) {
  const deadline = Date.now() + timeout;
  for (;;) {
    const value = await check();
    if (value) return value;
    if (Date.now() > deadline) fail(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 20));
  }
}

const base64Url = (bytes) =>
  btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");

async function hmacSha256(secret, text) {
  const encode = (s) => new TextEncoder().encode(s);
  const key = await crypto.subtle.importKey(
    "raw", encode(secret), { name: "HMAC", hash: "SHA-256" }, false, ["sign"]
  );
  return new Uint8Array(await crypto.subtle.sign("HMAC", key, encode(text)));
}

async function jwt(claims, secret) {
  const part = (value) => base64Url(new TextEncoder().encode(JSON.stringify(value)));
  const body = `${part({ alg: "HS256", typ: "JWT" })}.${part(claims)}`;
  return `${body}.${base64Url(await hmacSha256(secret, body))}`;
}

const inOneHour = () => Math.floor(Date.now() / 1000) + 3600;

/** A WebSocket whose traffic takes `ms` longer in each direction. */
function slowSocket(url, ms) {
  const real = new WebSocket(url);
  real.binaryType = "arraybuffer";
  const slow = {
    onmessage: null,
    onclose: null,
    get readyState() {
      return real.readyState;
    },
    send: (data) => setTimeout(() => real.readyState === 1 && real.send(data), ms),
    close: (code) => (code === undefined ? real.close() : real.close(code)),
  };
  real.onmessage = ({ data }) => setTimeout(() => slow.onmessage?.({ data }), ms);
  real.onclose = ({ code }) => setTimeout(() => slow.onclose?.({ code }), ms);
  return slow;
}

/** `[{ name, run }]`; call `leaveAll()` when done. */
export function createScenarios(env) {
  const rooms = [];
  const me = (room) => room.state.root?.players?.get(room.sessionId);

  async function enter(method, name, options, setup) {
    const client = new Client(env.base, undefined, { reconnection: { minDelayMs: 700 } });
    setup?.(client);
    const room = await client[method](name, options);
    rooms.push(room);
    return room;
  }

  const scenarios = [];
  const test = (name, run) => scenarios.push({ name, run });

  test("join options, identity, nested state and per-client view", async () => {
    const token = await jwt({ sub: "alice", exp: inOneHour() }, env.jwtSecret);
    const alice = await enter("create", "game", { mode: "view", name: "ignored" }, (c) => {
      c.auth.token = token;
    });
    const bob = await enter("joinById", alice.roomId, { name: "bob" });

    await until("both players", () => alice.state.root?.players.size === 2 && me(bob));
    assert(alice.state.root.players instanceof MapView, "players is a MapView");
    assert(alice.state.root.log instanceof ArrayView, "log is an ArrayView");
    assert.equal(me(alice).name, "alice", "verified claim wins");
    assert.equal(me(bob).name, "bob");
    assert.equal(me(alice).tags.get("team"), "blue");

    // Own private fields are visible, other players' are not.
    await until("own secret", () => me(alice).secret && me(bob).secret);
    assert.equal(me(alice).secret, `secret-${alice.sessionId}`);
    assert.deepEqual([...me(alice).hand].map((c) => c.value), [Number(alice.sessionId) * 10]);
    await until("bob in alice's view", () => alice.state.root.players.get(bob.sessionId)?.name);
    const bobSeenByAlice = alice.state.root.players.get(bob.sessionId);
    assert.equal(bobSeenByAlice.secret, undefined);
    assert.equal(bobSeenByAlice.hand, undefined);
    assert(
      ![...alice.state.entities.values()].some((e) => e.value === Number(bob.sessionId) * 10),
      "another player's card leaked"
    );

    const added = [];
    const hand = me(alice).hand;
    hand.onAdd((card) => added.push(card.value), false);
    alice.send("deal");
    await until("dealt card", () => hand.length === 2 && hand[1]?.value === 101);
    assert.equal(added.length, 1);
    alice.send("discard");
    await until("discard", () => hand.length === 1 && hand[0]?.value === 101);
    assert.equal(me(bob).hand.length, 1);

    const turns = [];
    bob.state.root.listen("turn", (value) => turns.push(value), false);
    alice.send("turn");
    await until("turn change", () => turns.includes(1));

    alice.send("hide");
    await until("hidden secret", () => me(alice).secret === undefined && !me(alice).hand);
    alice.send("reveal");
    await until("revealed secret", () => me(alice).secret && me(alice).hand?.[0]?.value === 101);
  });

  test("listeners added inside onAdd hear each element once", async () => {
    const host = await enter("create", "game", { mode: "listeners" });
    await until("own player", () => me(host));
    const heard = [];
    host.state.root.players.onAdd((player, id) => {
      // Registered while the join is still being announced.
      player.tags.onAdd((value, key) => heard.push(`${id}:${key}`));
      player.listen("name", (name) => heard.push(`${id}:name=${name}`));
    }, false);
    const guest = await enter("joinById", host.roomId, { name: "guest" });
    await until("guest announced", () => heard.length >= 2);
    await new Promise((r) => setTimeout(r, 150));
    assert.deepEqual(
      [...heard].sort(),
      [`${guest.sessionId}:name=guest`, `${guest.sessionId}:team`]
    );
  });

  test("the room knows each web client's round trip", async () => {
    const room = await enter("create", "game", { mode: "latency" });
    let measured = 0;
    room.onMessage("latency", (text) => (measured = Number(text)));
    // Zero until the server has measured it; lag compensation depends on it.
    await until("a measured round trip", () => {
      room.send("latency");
      return measured > 0;
    });
    assert(measured < 500, `round trip ${measured} ms`);
  });

  test("the client follows the server's clock and knows when the state is from", async () => {
    const room = await enter("create", "game", { mode: "clock" });
    await until("a clock", () => room.serverTime !== undefined);
    const turn = room.state.root.turn;
    room.send("turn");
    await until("the change", () => room.state.root.turn === turn + 1);
    const { tick, serverTime } = room.stateTime;
    assert(tick > 0, `tick ${tick}`);
    // On one machine the state is only moments old.
    const age = room.serverTime - serverTime;
    assert(age > -30 && age < 500, `state is ${age} ms old`);
    const before = room.serverTime;
    await until("time to pass", () => room.serverTime > before + 100);
    room.send("turn");
    await until("another change", () => room.state.root.turn === turn + 2);
    assert(room.stateTime.tick > tick && room.stateTime.serverTime > serverTime, "no newer");
  });

  test("a smoothed field moves evenly, a little in the past", async () => {
    const room = await enter("create", "game", { mode: "moving" });
    room.interpolate("pos", { delay: 120 });
    await until("movement", () => room.state.root.pos > 0 && room.renderTime !== undefined);
    await new Promise((r) => setTimeout(r, 600));

    const drawn = [];
    for (let frame = 0; frame < 60; frame++) {
      const time = room.renderTime;
      const pos = room.sample(room.state.root, "pos", time);
      drawn.push({ time, pos, newest: room.state.root.pos });
      await new Promise((r) => setTimeout(r, 8));
    }
    // 60 ticks a second: the position follows the render time at that rate.
    for (let i = 1; i < drawn.length; i++) {
      const moved = drawn[i].pos - drawn[i - 1].pos;
      const expected = (drawn[i].time - drawn[i - 1].time) * 0.06;
      assert(Math.abs(moved - expected) < 1.1, `frame ${i}: ${moved} for ${expected} ticks`);
    }
    // 120 ms behind is about 7 ticks.
    const behind = drawn.map((d) => d.newest - d.pos).sort((a, b) => a - b)[30];
    assert(behind > 4 && behind < 11, `${behind} ticks behind`);
    assert.equal(room.sample(room.state.root, "turn"), 0, "not smoothed: current value");
    assert.equal(room.sample(room.state.root, "nothing"), undefined);
  });

  test("commands run once each, in order, and are acknowledged", async () => {
    const room = await enter("create", "game", { mode: "commands" });
    await until("the tick rate", () => room.tickRate === 60);
    const acks = [];
    room.onCommandAck((number, tick) =>
      acks.push({ number, tick, moved: room.state.root.moved, seen: room.stateTime.tick })
    );
    // Never zero: every command changes the state, so every tick with one sends it.
    const step = (n) => (n % 5) + 1;
    let expected = 0;
    for (let i = 1; i <= 40; i++) {
      assert.equal(room.sendCommand(new Uint8Array([step(i)])), i);
      expected += step(i);
      await new Promise((r) => setTimeout(r, 17));
    }
    await until("the last acknowledgement", () => room.lastCommandAck?.number === 40);
    assert.equal(room.state.root.moved, expected, "each command exactly once");
    assert.equal(room.pendingCommands.length, 0);
    for (let i = 0; i < acks.length; i++) {
      const { number, tick, moved, seen } = acks[i];
      assert(i === 0 || number > acks[i - 1].number, "numbers rise");
      // The state it speaks of is already here.
      assert(seen >= tick, `state of tick ${seen}, acknowledged tick ${tick}`);
      let upTo = 0;
      for (let n = 1; n <= number; n++) upTo += step(n);
      assert(moved >= upTo, `${moved} moved after command ${number}, expected ${upTo}`);
    }
    await assert.rejects(
      (async () => room.sendCommand(new Uint8Array(200)))(),
      /at most 128 bytes/
    );
  });

  test("the player's own moves show at once and the server has the last word", async () => {
    // 160 ms there and back, so answers lag well behind.
    const room = await enter("create", "game", { mode: "predict" }, (c) => {
      c.options.createSocket = (url) => slowSocket(url, 80);
    });
    await until("own player", () => me(room));
    const prediction = room.predict(me(room), ["x"], (state, command) => {
      state.x += command[0];
    });
    const tick = () => new Promise((r) => setTimeout(r, 17));

    let waiting = 0;
    for (let i = 1; i <= 20; i++) {
      prediction.command(new Uint8Array([1]));
      // Moved before any answer can have come, and never counted twice while
      // answers to earlier commands arrive.
      assert.equal(prediction.state.x, i);
      await tick();
      assert.equal(prediction.state.x, i);
      assert.equal(prediction.view().x, i, "nothing to correct");
      waiting = Math.max(waiting, room.pendingCommands.length);
    }
    assert(waiting >= 6, `only ${waiting} commands were ever unanswered`);
    await until("the server to agree", () => room.pendingCommands.length === 0);
    assert.equal(me(room).x, 20);
    assert.equal(prediction.view().x, 20);

    // Walk into the wall: predicted past it, then put right.
    let furthest = 0;
    const drawn = [];
    for (let i = 0; i < 20; i++) {
      prediction.command(new Uint8Array([2]));
      furthest = Math.max(furthest, prediction.state.x);
      await tick();
      drawn.push(prediction.view().x);
    }
    assert(furthest > 30, `never ran ahead of the server: ${furthest}`);
    await until("the wall", () => {
      drawn.push(prediction.view().x);
      return room.pendingCommands.length === 0 && prediction.state.x === 30;
    });
    await until("the view to settle", () => {
      drawn.push(prediction.view().x);
      return drawn.at(-1) === 30;
    });
    // The correction is eased in: no single frame covers much of it.
    const back = drawn.slice(1).map((x, i) => drawn[i] - x);
    assert(Math.max(...back) < 4, `jumped back ${Math.max(...back)}`);
    prediction.stop();
    assert.equal(prediction.state, undefined);

    // Drawn between ticks: just after a command the view is still behind it.
    const smooth = room.predict(
      me(room),
      ["x"],
      (state, command) => {
        state.x += command[0];
      },
      { betweenTicks: true }
    );
    await until("the state again", () => smooth.state?.x === 30);
    const start = smooth.view().x;
    smooth.command(new Uint8Array([0]));
    smooth.command(new Uint8Array([2]));
    const early = smooth.view().x;
    await new Promise((r) => setTimeout(r, 40));
    assert.equal(start, 30);
    assert(early < 31.9, `not between ticks: ${early}`);
    assert.equal(smooth.state.x <= 32, true);
    smooth.stop();
  });

  test("players receive only those near them", async () => {
    const alice = await enter("create", "game", { mode: "aoi", at: 0 });
    await until("own player", () => me(alice));
    const players = alice.state.root.players;
    const came = [];
    const went = [];
    players.onAdd((player, id) => came.push(id), false);
    players.onRemove((player, id) => went.push(id));

    const bob = await enter("joinById", alice.roomId, { at: 2 });
    const carol = await enter("joinById", alice.roomId, { at: 50 });
    await until("the neighbour", () => players.get(bob.sessionId)?.x === 20);
    await until("carol alone", () => me(carol)?.x === 500);
    await new Promise((r) => setTimeout(r, 150));
    assert.deepEqual([...players.keys()].sort(), [alice.sessionId, bob.sessionId].sort());
    assert.deepEqual([...carol.state.root.players.keys()], [carol.sessionId]);
    assert(
      ![...alice.state.entities.values()].some((e) => e.x === 500),
      "a far player's entity arrived"
    );
    // Being near shows nothing private.
    assert.equal(players.get(bob.sessionId).secret, undefined);
    assert.equal(players.get(bob.sessionId).tags.get("team"), "blue");
    assert.equal(me(alice).secret, `secret-${alice.sessionId}`);

    carol.send("go", new Uint8Array([1]));
    await until("carol arriving", () => players.get(carol.sessionId)?.x === 10);
    assert(came.includes(carol.sessionId), "onAdd");
    await until("carol sees both", () => carol.state.root.players.size === 3);
    carol.send("go", new Uint8Array([60]));
    await until("carol leaving", () => !players.has(carol.sessionId));
    assert.deepEqual(went, [carol.sessionId]);
    carol.send("go", new Uint8Array([3]));
    await until("carol back", () => players.get(carol.sessionId)?.tags.get("team") === "blue");
  });

  test("a shot at where the target is drawn hits it", async () => {
    // No slowed socket here: it would delay the messages but not the pings the
    // server times the link with. The view delay alone puts the target about
    // seven units behind, far outside its radius of 1.5.
    const room = await enter("create", "game", { mode: "range" });
    room.interpolate("pos", { delay: 120 });
    const verdicts = [];
    room.onMessage("shot", (text) => verdicts.push(text));
    await until("a view", () => room.state.root.pos > 0 && room.renderTime !== undefined);
    // Long enough for the server to have heard the view delay.
    await new Promise((r) => setTimeout(r, 800));

    for (let i = 0; i < 10; i++) {
      const aim = room.sample(room.state.root, "pos");
      assert(room.state.root.pos - aim > 3, "the drawn target is behind");
      const bytes = new Uint8Array(4);
      new DataView(bytes.buffer).setFloat32(0, aim, true);
      room.sendCommand(bytes);
      await new Promise((r) => setTimeout(r, 120));
    }
    await until("the verdicts", () => verdicts.length === 10);
    const hits = verdicts.filter((v) => v === "1000:7").length;
    assert(hits >= 8, `${hits} of 10 hit: ${verdicts.join(" ")}`);

    // A shot well ahead of what is drawn misses.
    const bytes = new Uint8Array(4);
    new DataView(bytes.buffer).setFloat32(0, room.sample(room.state.root, "pos") + 60, true);
    room.sendCommand(bytes);
    await until("a miss", () => verdicts[10] === "miss");
  });

  test("walls stop shots and blasts, and projectiles touch what is near", async () => {
    const room = await enter("create", "game", { mode: "blast" });
    let answer;
    room.onMessage("probe", (text) => (answer = text));
    // Long enough for a few ticks of positions to be recorded.
    await new Promise((r) => setTimeout(r, 400));
    room.send("probe", "");
    await until("the answer", () => answer !== undefined);
    // A shielded blast, an unshielded one, a ball each way, a short step and a ray.
    assert.equal(answer, "5, 2 5:1 wall miss wall");
  });

  test("the room and the token checks can refuse a player", async () => {
    const host = await enter("create", "game", { mode: "refuse" });
    await assert.rejects(
      new Client(env.base).joinById(host.roomId, { name: "forbidden" }),
      /closed before joining/
    );
    await until("seat released", async () => {
      const list = await new Client(env.base).getAvailableRooms("game");
      return list.find((r) => r.id === host.roomId)?.clients === 1;
    });

    for (const token of [
      await jwt({ sub: "x", exp: inOneHour() }, "another-secret-another-secret"),
      await jwt({ sub: "x", exp: 1 }, env.jwtSecret),
      "not-a-token",
    ]) {
      const client = new Client(env.base);
      client.auth.token = token;
      await assert.rejects(client.joinOrCreate("game"), (e) => e.status === 401);
    }
  });

  test("matchmaking creates instances, filters, and hides private rooms", async () => {
    const client = new Client(env.base);
    const members = [];
    for (let i = 0; i < 4; i++) {
      members.push(await enter("joinOrCreate", "game", { mode: "ranked" }));
    }
    assert.equal(new Set(members.slice(0, 3).map((r) => r.roomId)).size, 1);
    assert(members[3].roomId !== members[0].roomId, "a full room gets a sibling");

    const casual = await enter("joinOrCreate", "game", { mode: "casual" });
    assert(!members.some((r) => r.roomId === casual.roomId), "filter_by ignored");
    await assert.rejects(client.join("game", { mode: "nonexistent" }), (e) => e.status === 404);

    const hidden = await enter("create", "game", { mode: "secret", hidden: "true" });
    const listing = await until("listing", async () => {
      const list = await client.getAvailableRooms("game");
      return !list.some((r) => r.id === hidden.roomId) && list;
    });
    assert.equal(listing.find((r) => r.id === casual.roomId).metadata.mode, "casual");
    await assert.rejects(client.join("game", { mode: "secret" }), (e) => e.status === 404);
    const guest = await enter("joinById", hidden.roomId);
    assert.equal(guest.roomId, hidden.roomId);

    if (env.canForgePreflight) {
      const preflight = await fetch(`${env.base}/matchmake/joinOrCreate/game`, {
        method: "OPTIONS",
        headers: { origin: "https://game.example", "access-control-request-method": "POST" },
      });
      assert.equal(preflight.status, 204);
      assert.equal(preflight.headers.get("access-control-allow-origin"), "*");
      assert(/authorization/.test(preflight.headers.get("access-control-allow-headers")));
    }
  });

  test("reconnection keeps state objects and drops what disappeared", async () => {
    const stays = await enter("create", "game", { mode: "reconnect" });
    const leaver = await enter("joinById", stays.roomId);
    await until("two players", () => stays.state.root?.players.size === 2);
    const players = stays.state.root.players;
    const self = me(stays);
    const sessionId = stays.sessionId;

    const events = [];
    stays.onDrop(() => events.push("drop"));
    stays.onReconnect(() => events.push("reconnect"));
    const removed = [];
    players.onRemove((_player, key) => removed.push(key));

    stays.ws.close(); // an unannounced loss of the connection
    await until("drop", () => events.includes("drop"));
    leaver.leave(); // happens while we are away
    await until("reconnect", () => events.includes("reconnect"));

    assert.equal(stays.sessionId, sessionId, "same seat");
    assert(stays.state.root.players === players, "map identity kept");
    assert(me(stays) === self, "entity identity kept");
    assert.deepEqual([...players.keys()], [sessionId], "ghost entry left behind");
    assert.deepEqual(removed, [leaver.sessionId]);
    assert(
      ![...stays.state.entities.values()].some((e) => e.name && e !== self),
      "ghost entity left behind"
    );

    const latency = await new Promise((resolve) => stays.ping(resolve));
    assert(latency >= 0 && latency < 2000, `latency ${latency}`);
  });

  test("leaving on purpose frees the seat at once and reaches the backend", async () => {
    const stays = await enter("create", "game", { mode: "leave" });
    const leaver = await enter("joinById", stays.roomId);
    await until("two players", () => stays.state.root?.players.size === 2);
    await env.clearHooks();
    let code;
    leaver.onLeave((c) => (code = c));
    leaver.leave();
    // `onDrop` would have held the seat for ten seconds.
    await until("removal", () => stays.state.root.players.size === 1, 2000);
    await until("close event", () => code === 4000);

    const hook = await until("webhook", async () =>
      (await env.hooks()).find((h) => h.body.includes('"left"'))
    );
    const timestamp = hook.headers["x-cyg-timestamp"];
    const mac = await hmacSha256(env.hookSecret, `${timestamp}.${hook.body}`);
    const hex = [...mac].map((b) => b.toString(16).padStart(2, "0")).join("");
    assert.equal(hook.headers["x-cyg-signature"], `sha256=${hex}`);
    const payload = JSON.parse(hook.body);
    assert.equal(payload.room, stays.roomId);
    assert.equal(payload.roomType, "game");
    assert.deepEqual(payload.data, { id: leaver.sessionId });

    const saved = [];
    stays.onMessage("saved", (text) => saved.push(text));
    stays.send("save");
    await until("webhook reply", () => saved.includes("200 stored"));
    assert((await env.hooks()).some((h) => JSON.parse(h.body).data?.key === "best"));
  });

  test("the queue seats a group in one new room and the lobby announces it", async () => {
    const lobby = await enter("joinOrCreate", "lobby");
    const announced = [];
    lobby.onMessage("+", (listing) => announced.push(listing.id));

    const client = new Client(env.base);
    const matched = [];
    for (let i = 0; i < 2; i++) {
      const queue = await client.joinOrCreate("queue");
      rooms.push(queue);
      queue.onMessage("match_ready", (seat) => matched.push({ queue, seat }));
    }
    await until("match", () => matched.length === 2);
    assert.equal(matched[0].seat.roomId, matched[1].seat.roomId);
    const players = [];
    for (const { queue, seat } of matched) {
      queue.leave();
      const room = await client.consumeSeatReservation(seat);
      rooms.push(room);
      players.push(room);
    }
    await until("both in the match", () => players[0].state.root?.players.size === 2);
    await until("lobby event", () => announced.includes(matched[0].seat.roomId));
  });

  return {
    scenarios,
    leaveAll: () => rooms.splice(0).forEach((room) => room.leave()),
  };
}
