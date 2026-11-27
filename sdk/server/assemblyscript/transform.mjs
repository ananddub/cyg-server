import { Transform } from "assemblyscript/transform";
import {
  CommonFlags,
  Node,
  NodeKind,
  Parser,
  SourceKind,
} from "assemblyscript";

function rebindSource(node, targetSource) {
  if (!node || typeof node !== "object") return;
  if (Array.isArray(node)) {
    for (const item of node) rebindSource(item, targetSource);
    return;
  }
  if (node.range && node.range.source !== targetSource) {
    node.range.source = targetSource;
  }
  for (const key of Object.keys(node)) {
    if (key === "parent" || key === "source") continue;
    const val = node[key];
    if (val && typeof val === "object") rebindSource(val, targetSource);
  }
}

function parseMember(source, _classDecl, code) {
  const p = new Parser();
  p.parseFile(`class __CygTmp { ${code} }`, source.normalizedPath, false);
  const member = p.sources[0].statements[0].members[0];
  rebindSource(member, source);
  return member;
}

function parseStatements(source, code) {
  const p = new Parser();
  p.parseFile(code, source.normalizedPath, false);
  const stmts = p.sources[0].statements;
  rebindSource(stmts, source);
  return stmts;
}

function getTypeDecoratorArgs(member) {
  if (!member.decorators || member.decorators.length === 0) return null;
  for (const dec of member.decorators) {
    if (dec.name && dec.name.text === "type" && dec.args && dec.args.length >= 1) {
      // Decorated primitives are unreliable unless the second argument is `true`;
      // references and collections are always reliable.
      const reliable = dec.args.length >= 2 && dec.args[1].kind === NodeKind.True;
      const arg = dec.args[0];
      // `@type(Player)`, `@type([Player])`, `@type({ map: Player })`, `@type("int32")`
      if (arg.kind === NodeKind.Identifier) {
        return { dec, kind: "ref", className: arg.text, reliable: true };
      }
      if (arg.kind === NodeKind.Literal && Array.isArray(arg.elementExpressions)) {
        return { dec, kind: "array", elemType: elementType(arg.elementExpressions[0]), reliable: true };
      }
      if (arg.kind === NodeKind.Literal && arg.names && arg.names.length === 1) {
        const container = arg.names[0].text === "map" ? "map" : "array";
        return { dec, kind: container, elemType: elementType(arg.values[0]), reliable: true };
      }
      return { dec, kind: arg.value, reliable };
    }
  }
  return null;
}

function mapSyncMethod(kind) {
  switch (kind) {
    case "f32":
    case "number":
      return { tsType: "f32", sync: "_syncF32" };
    case "i32":
    case "int32":
    case "uint32":
      return { tsType: "i32", sync: "_syncI32" };
    case "bool":
    case "boolean":
      return { tsType: "bool", sync: "_syncBool" };
    case "string":
    case "str":
      return { tsType: "string", sync: "_syncStr" };
    default:
      throw new Error(`Unsupported @type("${kind}") in Schema class`);
  }
}

function mapReaderMethod(typeNode) {
  if (!typeNode || !typeNode.name || !typeNode.name.identifier) return null;
  switch (typeNode.name.identifier.text) {
    case "f32":
    case "number":
      return "f32()";
    case "i32":
      return "i32()";
    case "u32":
      return "u32()";
    case "u8":
      return "u8()";
    case "bool":
    case "boolean":
      return "bool()";
    case "string":
      return "str()";
    default:
      return null;
  }
}

const PRIMITIVE_ELEMENTS = {
  number: "f32", float32: "f32", f32: "f32",
  int32: "i32", uint32: "i32", i32: "i32",
  boolean: "bool", bool: "bool",
  string: "string", str: "string",
};

/** AssemblyScript element type of `t.map(...)` / `t.array(...)` / `@type` containers. */
function elementType(node) {
  if (node.kind === NodeKind.Identifier) return node.text;
  if (node.kind === NodeKind.Literal && typeof node.value === "string") {
    const name = PRIMITIVE_ELEMENTS[node.value];
    if (name) return name;
  }
  if (node.kind === NodeKind.Call && node.expression && node.expression.kind === NodeKind.PropertyAccess) {
    const method = node.expression.property.text;
    if (PRIMITIVE_ELEMENTS[method]) return PRIMITIVE_ELEMENTS[method];
    if ((method === "map" || method === "array") && node.args.length >= 1) {
      const container = method === "map" ? "MapSchema" : "ArraySchema";
      return `${container}<${elementType(node.args[0])}>`;
    }
    if (method === "ref" && node.args.length >= 1) return node.args[0].text;
  }
  throw new Error("Unsupported element type in t.map(...) / t.array(...)");
}

/** Whether a `state` field can be a Schema object (not a primitive of the room's own). */
function isSchemaTyped(typeNode) {
  const name = typeNode?.name?.identifier?.text;
  return !!name && !/^(i8|u8|i16|u16|i32|u32|i64|u64|f32|f64|bool|string|isize|usize)$/.test(name);
}

function syncFlags(reliable, view) {
  return (reliable ? 1 : 0) | (view ? 2 : 0);
}

/** Members of a field that holds a nested schema or a collection. */
function referenceMembers(name, type, id, flags) {
  const backing = `_${name}`;
  return {
    accessors: [
      `get ${name}(): ${type} { return this.${backing}; }`,
      `set ${name}(v: ${type}) { const prev = this.${backing}; if (prev != v) prev._remove(); this.${backing} = v; this._syncRef(${id}, v, ${flags}); v._syncAll(); }`,
    ],
    syncLine: `this._syncRef(${id}, this.${backing}, ${flags}); this.${backing}._syncAll();`,
    removeLine: `this.${backing}._remove();`,
  };
}

/** `_syncAll` and `_remove` overrides for a schema class. */
function lifecycleMembers(syncLines, removeLines) {
  const members = [];
  if (syncLines.length > 0) {
    members.push(`_syncAll(): void { super._syncAll(); ${syncLines.join(" ")} }`);
  }
  if (removeLines.length > 0) {
    members.push(`_remove(): void { ${removeLines.join(" ")} super._remove(); }`);
  }
  return members;
}

function parseSchemaFieldExpr(expr) {
  // Unwrap chains like `t.number().default(0).unreliable()` or `.reliable()`
  let reliable = true;
  let view = false;
  let defaultVal = null;
  let cur = expr;
  // A bare class name is a nested schema field.
  if (cur && cur.kind === NodeKind.Identifier) {
    return { kind: "ref", className: cur.text, reliable, view };
  }
  while (cur && cur.kind === NodeKind.Call) {
    const callee = cur.expression;
    if (callee && callee.kind === NodeKind.PropertyAccess) {
      const method = callee.property.text;
      if (method === "default" && cur.args && cur.args.length >= 1) {
        const arg = cur.args[0];
        if (arg.kind === NodeKind.Literal && arg.value !== undefined) {
          defaultVal = String(arg.value);
        } else if (arg.kind === NodeKind.True) {
          defaultVal = "true";
        } else if (arg.kind === NodeKind.False) {
          defaultVal = "false";
        }
        cur = callee.expression;
        continue;
      }
      if (method === "unreliable") {
        reliable = false;
        cur = callee.expression;
        continue;
      }
      if (method === "reliable") {
        reliable = true;
        cur = callee.expression;
        continue;
      }
      if (method === "view") {
        view = true;
        cur = callee.expression;
        continue;
      }
      if ((method === "map" || method === "array") && cur.args && cur.args.length >= 1) {
        return { kind: method, elemType: elementType(cur.args[0]), reliable, view };
      }
      if (method === "ref" && cur.args && cur.args.length >= 1) {
        return { kind: "ref", className: cur.args[0].text, reliable, view };
      }
      if (method === "string") {
        return { kind: "string", defaultVal: defaultVal !== null ? JSON.stringify(defaultVal) : '""', reliable, view };
      }
      if (method === "number" || method === "float32") {
        return { kind: "f32", defaultVal: defaultVal ?? "0", reliable, view };
      }
      if (method === "int32" || method === "uint32" || method === "i32") {
        return { kind: "i32", defaultVal: defaultVal ?? "0", reliable, view };
      }
      if (method === "boolean" || method === "bool") {
        return { kind: "bool", defaultVal: defaultVal ?? "false", reliable, view };
      }
    }
    break;
  }
  return null;
}

function mapKindCode(kind) {
  switch (kind) {
    case "i32":
    case "int32":
    case "uint32":
      return 1;
    case "f32":
    case "number":
    case "float32":
      return 2;
    case "bool":
    case "boolean":
      return 3;
    case "string":
    case "str":
      return 4;
    case "ref":
    case "map":
    case "array":
      return 5;
    default:
      return 2;
  }
}

/**
 * Wire field ids are one namespace per room module. Fields sharing a name and kind
 * share an id; anything else gets its own, so two classes can never collide.
 */
export function createFieldRegistry() {
  const ids = new Map();
  return {
    id(name, kindCode) {
      const key = `${kindCode}:${name}`;
      let id = ids.get(key);
      if (id === undefined) {
        id = ids.size;
        if (id > 255) throw new Error("More than 256 distinct synced fields in one room module");
        ids.set(key, id);
      }
      return id;
    },
    descriptor() {
      return [...ids].map(([key, id]) => {
        const sep = key.indexOf(":");
        return `${id}:${key.slice(0, sep)}:${key.slice(sep + 1)}`;
      }).join(",");
    },
  };
}

function tryTransformSchemaVar(stmt, source, registry) {
  if (stmt.kind !== NodeKind.Variable || !stmt.declarations || stmt.declarations.length !== 1) {
    return null;
  }
  const decl = stmt.declarations[0];
  const init = decl.initializer;
  if (
    !init ||
    init.kind !== NodeKind.Call ||
    !init.expression ||
    init.expression.kind !== NodeKind.Identifier ||
    init.expression.text !== "schema" ||
    !init.args ||
    init.args.length < 1 ||
    init.args[0].kind !== NodeKind.Literal
  ) {
    return null;
  }
  const obj = init.args[0];
  if (!obj.names || !obj.values) return null;

  const className = decl.name.text;
  const membersCode = [];
  const syncAllLines = [];
  const removeLines = [];

  for (let i = 0; i < obj.names.length; i++) {
    const fieldName = obj.names[i].text;
    const spec = parseSchemaFieldExpr(obj.values[i]);
    if (!spec) continue;
    const id = registry.id(fieldName, mapKindCode(spec.kind));
    const flags = syncFlags(spec.reliable, spec.view);
    const backing = `_${fieldName}`;
    if (spec.kind === "map" || spec.kind === "array" || spec.kind === "ref") {
      const type =
        spec.kind === "ref"
          ? spec.className
          : `${spec.kind === "map" ? "MapSchema" : "ArraySchema"}<${spec.elemType}>`;
      const members = referenceMembers(fieldName, type, id, flags);
      membersCode.push(`${backing}: ${type} = new ${type}();`, ...members.accessors);
      syncAllLines.push(members.syncLine);
      removeLines.push(members.removeLine);
    } else {
      const { tsType, sync } = mapSyncMethod(spec.kind);
      membersCode.push(`${backing}: ${tsType} = ${spec.defaultVal};`);
      membersCode.push(`get ${fieldName}(): ${tsType} { return this.${backing}; }`);
      membersCode.push(
        `set ${fieldName}(v: ${tsType}) { this.${backing} = v; this.${sync}(${id}, v, ${flags}); }`
      );
      syncAllLines.push(`this.${sync}(${id}, this.${backing}, ${flags});`);
    }
  }
  membersCode.push(...lifecycleMembers(syncAllLines, removeLines));

  const clsStmt = parseStatements(
    source,
    `class ${className} extends Schema { ${membersCode.join("\n")} }`
  )[0];
  return clsStmt;
}

function replaceThisInNode(node, replacementName) {
  if (!node || typeof node !== "object") return false;
  let replaced = false;
  if (Array.isArray(node)) {
    for (let i = 0; i < node.length; i++) {
      const child = node[i];
      if (child && child.kind === NodeKind.This) {
        node[i] = Node.createIdentifierExpression(replacementName, child.range);
        replaced = true;
      } else if (replaceThisInNode(child, replacementName)) {
        replaced = true;
      }
    }
    return replaced;
  }
  for (const key of Object.keys(node)) {
    if (key === "range" || key === "parent" || key === "source") continue;
    const val = node[key];
    if (val && typeof val === "object") {
      if (val.kind === NodeKind.This) {
        node[key] = Node.createIdentifierExpression(replacementName, val.range);
        replaced = true;
      } else if (replaceThisInNode(val, replacementName)) {
        replaced = true;
      }
    }
  }
  return replaced;
}

function rewriteCallbackFn(fnExpr, enclosingClassName, source, messageClassesNeeded) {
  const decl = fnExpr.declaration;
  const sig = decl && decl.signature;
  if (!sig || !sig.parameters || sig.parameters.length < 2) return fnExpr;

  const clientParam = sig.parameters[0].name.text;
  const msgParamNode = sig.parameters[1];
  const msgParamName = msgParamNode.name.text;
  const msgTypeName =
    msgParamNode.type &&
    msgParamNode.type.name &&
    msgParamNode.type.name.identifier &&
    msgParamNode.type.name.identifier.text !== "Reader"
      ? msgParamNode.type.name.identifier.text
      : null;

  const usedThis = enclosingClassName ? replaceThisInNode(decl.body, "__cygRoom") : false;

  const rawParamName = msgTypeName ? "__cygReader" : msgParamName;
  const roomParam = sig.parameters.length > 2 ? sig.parameters[2].name.text : "__cygRoomArg";
  const newFnStmt = parseStatements(
    source,
    `const __tmp = (${clientParam}: Client, ${rawParamName}: Reader, ${roomParam}: Room): void => {};`
  )[0];
  const newFnExpr = newFnStmt.declarations[0].initializer;
  newFnExpr.declaration.body = decl.body;

  const prefix = [];
  if (msgTypeName) {
    messageClassesNeeded.add(msgTypeName);
    prefix.push(
      parseStatements(source, `const ${msgParamName} = ${msgTypeName}._decode(__cygReader);`)[0]
    );
  }
  if (usedThis && enclosingClassName) {
    prefix.push(
      parseStatements(source, `const __cygRoom = ${roomParam} as ${enclosingClassName};`)[0]
    );
  }
  if (prefix.length > 0 && newFnExpr.declaration.body && Array.isArray(newFnExpr.declaration.body.statements)) {
    newFnExpr.declaration.body.statements.unshift(...prefix);
  }
  return newFnExpr;
}

function rewriteOnMessageCalls(node, enclosingClassName, source, messageClassesNeeded) {
  if (!node || typeof node !== "object") return;
  if (Array.isArray(node)) {
    for (const item of node) rewriteOnMessageCalls(item, enclosingClassName, source, messageClassesNeeded);
    return;
  }
  if (
    node.kind === NodeKind.Call &&
    node.expression &&
    node.expression.kind === NodeKind.PropertyAccess &&
    node.expression.property &&
    node.expression.property.text === "onMessage" &&
    node.args &&
    node.args.length >= 2 &&
    node.args[1].kind === NodeKind.Function
  ) {
    node.args[1] = rewriteCallbackFn(node.args[1], enclosingClassName, source, messageClassesNeeded);
  }
  for (const key of Object.keys(node)) {
    if (key === "range" || key === "parent" || key === "source") continue;
    const val = node[key];
    if (val && typeof val === "object") {
      rewriteOnMessageCalls(val, enclosingClassName, source, messageClassesNeeded);
    }
  }
}

export default class CygSchemaTransform extends Transform {
  afterParse(parser) {
    const registry = createFieldRegistry();
    const entries = [];
    const rootImports = new Set();

    for (const source of parser.sources) {
      if (source.isLibrary) continue;

      const messageClassesNeeded = new Set();
      const classesByName = new Map();
      let roomClassName = null;
      let cygImportPath = null;

      // Pass 1: transform `schema({ ... })` variables into `class ... extends Schema`
      for (let i = 0; i < source.statements.length; i++) {
        const clsStmt = tryTransformSchemaVar(source.statements[i], source, registry);
        if (clsStmt) {
          source.statements[i] = clsStmt;
        }
      }

      // Pass 2: classes, `messages = { ... }`, `onMessage(...)`, and `@type(...)`
      for (const stmt of source.statements) {
        if (stmt.kind === NodeKind.Import && stmt.path && stmt.path.value.endsWith("cyg")) {
          cygImportPath = stmt.path.value;
          if (stmt.declarations) {
            stmt.declarations = stmt.declarations.filter(
              (d) =>
                !(
                  d.foreignName &&
                  (d.foreignName.text === "type" ||
                    d.foreignName.text === "schema" ||
                    d.foreignName.text === "t")
                )
            );
          }
        }
        if (stmt.kind !== NodeKind.ClassDeclaration) continue;
        classesByName.set(stmt.name.text, stmt);

        const isRoom =
          stmt.extendsType &&
          stmt.extendsType.name &&
          stmt.extendsType.name.identifier &&
          stmt.extendsType.name.identifier.text === "Room";

        if (isRoom) {
          roomClassName = stmt.name.text;
          stmt.flags &= ~CommonFlags.Export;
          rewriteOnMessageCalls(stmt, roomClassName, source, messageClassesNeeded);

          // Handle `onInput(client: Client, input: SomeMsg)` or `onInput(client: Client, data: Uint8Array)`
          const onInputMethod = stmt.members.find(
            (m) => m.kind === NodeKind.MethodDeclaration && m.name.text === "onInput"
          );
          if (
            onInputMethod &&
            onInputMethod.signature &&
            onInputMethod.signature.parameters &&
            onInputMethod.signature.parameters.length >= 2
          ) {
            const p0 = onInputMethod.signature.parameters[0];
            const p1 = onInputMethod.signature.parameters[1];
            const typeName =
              p1.type && p1.type.name && p1.type.name.identifier
                ? p1.type.name.identifier.text
                : null;
            if (typeName && typeName !== "Reader") {
              const clientParam = p0.name.text;
              const msgParam = p1.name.text;
              const dummyMethod = parseMember(
                source,
                stmt,
                `onInput(${clientParam}: Client, __cygReader: Reader): void {}`
              );
              onInputMethod.signature = dummyMethod.signature;
              let decodeStmt;
              if (typeName === "Uint8Array") {
                decodeStmt = parseStatements(
                  source,
                  `const ${msgParam} = __cygReader.bytes();`
                )[0];
              } else {
                messageClassesNeeded.add(typeName);
                decodeStmt = parseStatements(
                  source,
                  `const ${msgParam} = ${typeName}._decode(__cygReader);`
                )[0];
              }
              if (onInputMethod.body && Array.isArray(onInputMethod.body.statements)) {
                onInputMethod.body.statements.unshift(decodeStmt);
              }
            }
          }

          // Handle `messages = { move: (client, message) => { ... } }`
          const msgFieldIdx = stmt.members.findIndex(
            (m) =>
              m.kind === NodeKind.FieldDeclaration &&
              m.name.text === "messages" &&
              m.initializer &&
              m.initializer.kind === NodeKind.Literal
          );
          if (msgFieldIdx !== -1) {
            const msgObj = stmt.members[msgFieldIdx].initializer;
            stmt.members.splice(msgFieldIdx, 1);

            if (msgObj.names && msgObj.values) {
              const onCreateStmts = [];
              for (let j = 0; j < msgObj.names.length; j++) {
                const msgName = msgObj.names[j].text;
                const fnVal = msgObj.values[j];
                if (fnVal.kind !== NodeKind.Function) continue;
                const rewrittenFn = rewriteCallbackFn(fnVal, roomClassName, source, messageClassesNeeded);
                const callStmt = parseStatements(source, `this.onMessage("${msgName}", __cb);`)[0];
                callStmt.expression.args[1] = rewrittenFn;
                onCreateStmts.push(callStmt);
              }
              if (onCreateStmts.length > 0) {
                const existingOnCreate = stmt.members.find(
                  (m) => m.kind === NodeKind.MethodDeclaration && m.name.text === "onCreate"
                );
                if (existingOnCreate && existingOnCreate.body && existingOnCreate.body.statements) {
                  existingOnCreate.body.statements.unshift(...onCreateStmts);
                } else {
                  const onCreateMethod = parseMember(source, stmt, `onCreate(): void {}`);
                  onCreateMethod.body.statements.push(...onCreateStmts);
                  stmt.members.push(onCreateMethod);
                }
              }
            }
          }
        }

        // @type(...) fields -> getters/setters + `_syncAll()` / `_remove()`
        const generated = [];
        const syncAllLines = [];
        const removeLines = [];

        for (const member of stmt.members) {
          if (member.kind !== NodeKind.FieldDeclaration) continue;
          const info = getTypeDecoratorArgs(member);
          if (!info) continue;

          const name = member.name.text;
          const backing = `_${name}`;
          const view = (member.decorators || []).some((d) => d.name && d.name.text === "view");
          const flags = syncFlags(info.reliable, view);
          const fieldId = registry.id(name, mapKindCode(info.kind));
          member.decorators = member.decorators.filter(
            (d) => d !== info.dec && !(d.name && d.name.text === "view")
          );
          member.name.text = backing;

          let codes;
          if (info.kind === "map" || info.kind === "array" || info.kind === "ref") {
            const type =
              info.kind === "ref"
                ? info.className
                : `${info.kind === "map" ? "MapSchema" : "ArraySchema"}<${info.elemType}>`;
            const members = referenceMembers(name, type, fieldId, flags);
            codes = members.accessors;
            syncAllLines.push(members.syncLine);
            removeLines.push(members.removeLine);
          } else {
            const { tsType, sync } = mapSyncMethod(info.kind);
            codes = [
              `get ${name}(): ${tsType} { return this.${backing}; }`,
              `set ${name}(v: ${tsType}) { this.${backing} = v; this.${sync}(${fieldId}, v, ${flags}); }`,
            ];
            syncAllLines.push(`this.${sync}(${fieldId}, this.${backing}, ${flags});`);
          }
          const [getter, setter] = codes.map((code) => parseMember(source, stmt, code));
          getter.flags |= CommonFlags.Get | CommonFlags.Public;
          setter.flags |= CommonFlags.Set | CommonFlags.Public;
          generated.push(getter, setter);
        }

        if (generated.length > 0) {
          for (const g of generated) stmt.members.push(g);
          for (const code of lifecycleMembers(syncAllLines, removeLines)) {
            stmt.members.push(parseMember(source, stmt, code));
          }
        }

        // A room's `state` field is the root of the synced state.
        if (isRoom) {
          const stateField = stmt.members.find(
            (m) =>
              m.kind === NodeKind.FieldDeclaration &&
              m.name.text === "state" &&
              isSchemaTyped(m.type)
          );
          if (stateField) {
            stmt.members.push(
              parseMember(source, stmt, `_rootState(): SyncNode | null { return this.state; }`)
            );
            rootImports.add(source);
          }
        }
      }

      const importsSyncNode = source.statements.some(
        (s) => s.kind === NodeKind.Import && s.declarations?.some((d) => d.name?.text === "SyncNode")
      );
      if (rootImports.has(source) && cygImportPath && !importsSyncNode) {
        source.statements.unshift(
          ...parseStatements(source, `import { SyncNode } from "${cygImportPath}";`)
        );
      }

      // Generate `static _decode(r: Reader): MsgClass` for any message class used in onMessage/messages
      for (const msgName of messageClassesNeeded) {
        const cls = classesByName.get(msgName);
        if (!cls) continue;
        const decodeLines = [`const m = new ${msgName}();`];
        for (const member of cls.members) {
          if (member.kind !== NodeKind.FieldDeclaration) continue;
          const readerCall = mapReaderMethod(member.type);
          if (readerCall) {
            decodeLines.push(`m.${member.name.text} = r.${readerCall};`);
          }
        }
        decodeLines.push("return m;");
        const decodeFn = parseMember(
          source,
          cls,
          `static _decode(r: Reader): ${msgName} { ${decodeLines.join(" ")} }`
        );
        if (decodeFn) {
          decodeFn.flags |= CommonFlags.Static | CommonFlags.Public;
          cls.members.push(decodeFn);
        }
      }

      if (roomClassName && cygImportPath && source.sourceKind === SourceKind.UserEntry) {
        entries.push({ source, roomClassName, cygImportPath });
      }
    }

    // Auto-mount Room and export WASM hooks in the entry file. This runs after every
    // source was visited so the registered descriptor covers all schema classes.
    const descriptor = registry.descriptor();
    for (const { source, roomClassName, cygImportPath } of entries) {
      const schemaCall = descriptor.length > 0 ? `__cygRegisterSchema("${descriptor}");` : "";
      // Rooms registered with `defineRoom` are chosen by room type at run time;
      // otherwise the file's room class is mounted directly.
      const definesRooms = source.statements.some(
        (s) => s.kind === NodeKind.Expression && s.expression.kind === NodeKind.Call &&
          s.expression.expression.kind === NodeKind.Identifier &&
          s.expression.expression.text === "defineRoom"
      );
      const exportsHooks = source.statements.some(
        (s) => s.kind === NodeKind.Export && s.path && s.path.value.endsWith("cyg")
      );
      const mount = definesRooms ? "" : `__cygMount(new ${roomClassName}());`;
      const exports = exportsHooks
        ? ""
        : `export { alloc, on_auth, on_webhook, on_create, on_join, on_drop, on_reconnect, on_tick, on_input, on_command, on_leave, on_dispose } from "${cygImportPath}";`;
      const injected = parseStatements(
        source,
        `import { Reader, mountRoom as __cygMount, _registerSchemaDesc as __cygRegisterSchema } from "${cygImportPath}";
         ${schemaCall}
         ${mount}
         ${exports}`
      );
      for (const s of injected) source.statements.push(s);
    }
  }
}
