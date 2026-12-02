/**
 * Compile-time guards (never imported, so never bundled): `tsc --noEmit` fails when the typed layer
 * stops rejecting what it must. Each `@ts-expect-error` line has to be an error, or tsc complains
 * that the directive is unused.
 */
import type { GameState, Car, Player, PlayerInput } from "../shared/schema.ts";
import type { NetRoom } from "./CygNet.ts";
import type { Predict, Reconciler } from "./Predict.ts";
import type { EntityOf, FieldOf, Kind, TownOptions } from "./cyg.gen.ts";
import { TownRoom } from "./cyg.gen.ts";

declare const predict: Predict;
declare const net: NetRoom;
declare const me: Reconciler<Player, PlayerInput>;
declare const player: Player;
declare const car: Car;

// drawn / sampled reads take the entity's own numeric fields
predict.value(player, "yaw");
predict.value(car, "yaw");
predict.pose(car, ["x", "z", "yaw"], {});
me.display("yawRate");
// @ts-expect-error a typo
predict.value(player, "yaww");
// @ts-expect-error cars have no yawRate
predict.value(car, "yawRate");
// @ts-expect-error not a number
predict.value(player, "name");
// @ts-expect-error a typo in a pose list
predict.pose(car, ["x", "zz"], {});
// @ts-expect-error a typo on the reconciler
me.display("yaww");
// @ts-expect-error a typo in the smoother's channels
void ((o: NonNullable<Parameters<typeof Reconciler.create<Player, PlayerInput>>[2]["pose"]>) => o.channels = ["x", "yaww"]);

// state hooks are typed per kind
net.cb.onAdd("cars", (c, key: string) => void (c.hp + key.length));
// @ts-expect-error no such kind
net.cb.onAdd("playerz", () => {});
// @ts-expect-error no such field on a car
net.cb.onChange("cars", (c) => c.yawRate);
// @ts-expect-error a typo in listen
net.cb.listen(player, "hpp", () => {});

// the generated types
export type _P = EntityOf<"players">["yawRate"];
export type _F = FieldOf<"cars">;
export type _K = GameState[Kind];

// typed join options, typed room
const opts: TownOptions = { name: "x", look: 1 };
void TownRoom.connect("http://x", { options: opts });
// @ts-expect-error `nick` is not a join option
void TownRoom.connect("http://x", { options: { nick: "x" } });
declare const room: TownRoom;
room.msg.Honk();
// @ts-expect-error the raw room is private to the wrapper
void room.raw;
// @ts-expect-error no such client message
room.msg.Hoonk();
room.onMessage("Shot", () => {});
// @ts-expect-error no such server message
room.onMessage("Shoot", () => {});
