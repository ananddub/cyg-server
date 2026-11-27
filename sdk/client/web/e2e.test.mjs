// End-to-end tests in Node: a real server process, a real AssemblyScript room and
// the web SDK. The same scenarios run in a browser via `testing/serve.mjs`.
//
//   cargo build -p cyg-server
//   (cd sdk/server/assemblyscript && npm install)
//   node --test sdk/client/web/e2e.test.mjs
import { after, before, describe, test } from "node:test";

import { createScenarios } from "./testing/scenarios.mjs";
import { HOOK_SECRET, JWT_SECRET, missing, startStack } from "./testing/stack.mjs";

describe("server and web SDK", { skip: missing }, () => {
  let stack;
  const env = {
    jwtSecret: JWT_SECRET,
    hookSecret: HOOK_SECRET,
    canForgePreflight: true,
    hooks: () => stack.hooks,
    clearHooks: () => (stack.hooks.length = 0),
  };
  const suite = createScenarios(env);

  before(async () => {
    stack = await startStack();
    env.base = stack.base;
  });

  after(async () => {
    suite.leaveAll();
    await stack?.stop();
  });

  for (const scenario of suite.scenarios) test(scenario.name, scenario.run);
});
