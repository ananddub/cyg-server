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
      const kind = dec.args[0].value;
      const reliable =
        dec.args.length >= 2 && dec.args[1].kind === NodeKind.True ? "true" : "false";
      return { dec, kind, reliable };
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

function parseSchemaFieldExpr(expr) {
  // Unwrap chains like `t.number().default(0).unreliable()` or `.reliable()`
  let reliable = true;
  let defaultVal = null;
  let cur = expr;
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
      if (method === "map" && cur.args && cur.args.length >= 1 && cur.args[0].kind === NodeKind.Identifier) {
        return { kind: "map", elemType: cur.args[0].text };
      }
      if (method === "array" && cur.args && cur.args.length >= 1) {
        const arg0 = cur.args[0];
        let elem = "f32";
        if (arg0.kind === NodeKind.Identifier) {
          elem = arg0.text;
        } else if (arg0.kind === NodeKind.Call && arg0.expression && arg0.expression.kind === NodeKind.PropertyAccess) {
          const inner = arg0.expression.property.text;
          if (inner === "int32" || inner === "uint32" || inner === "i32") elem = "i32";
          else if (inner === "boolean" || inner === "bool") elem = "bool";
          else if (inner === "string") elem = "string";
        }
        return { kind: "array", elemType: elem };
      }
      if (method === "string") {
        return { kind: "string", defaultVal: defaultVal !== null ? JSON.stringify(defaultVal) : '""', reliable };
      }
      if (method === "number" || method === "float32") {
        return { kind: "f32", defaultVal: defaultVal ?? "0", reliable };
      }
      if (method === "int32" || method === "uint32" || method === "i32") {
        return { kind: "i32", defaultVal: defaultVal ?? "0", reliable };
      }
      if (method === "boolean" || method === "bool") {
        return { kind: "bool", defaultVal: defaultVal ?? "false", reliable };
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

  for (let i = 0; i < obj.names.length; i++) {
    const fieldName = obj.names[i].text;
    const spec = parseSchemaFieldExpr(obj.values[i]);
    if (!spec) continue;
    if (spec.kind === "map") {
      membersCode.push(`${fieldName}: MapSchema<${spec.elemType}> = new MapSchema<${spec.elemType}>();`);
    } else if (spec.kind === "array") {
      membersCode.push(`${fieldName}: ArraySchema<${spec.elemType}> = new ArraySchema<${spec.elemType}>();`);
    } else {
      const { tsType, sync } = mapSyncMethod(spec.kind);
      const id = registry.id(fieldName, mapKindCode(spec.kind));
      const backing = `_${fieldName}`;
      membersCode.push(`${backing}: ${tsType} = ${spec.defaultVal};`);
      membersCode.push(`get ${fieldName}(): ${tsType} { return this.${backing}; }`);
      membersCode.push(
        `set ${fieldName}(v: ${tsType}) { this.${backing} = v; this.${sync}(${id}, v, ${spec.reliable}); }`
      );
      syncAllLines.push(`this.${sync}(${id}, this.${backing}, ${spec.reliable});`);
    }
  }

  if (syncAllLines.length > 0) {
    membersCode.push(`_syncAll(): void { super._syncAll(); ${syncAllLines.join(" ")} }`);
  }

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
  const newFnStmt = parseStatements(
    source,
    `const __tmp = (${clientParam}: Client, ${rawParamName}: Reader, __cygRoomArg: Room): void => {};`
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
      parseStatements(source, `const __cygRoom = __cygRoomArg as ${enclosingClassName};`)[0]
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

        // @type(...) fields -> getters/setters + `_syncAll()`
        const generated = [];
        const syncAllLines = [];

        for (const member of stmt.members) {
          if (member.kind !== NodeKind.FieldDeclaration) continue;
          const info = getTypeDecoratorArgs(member);
          if (!info) continue;

          const name = member.name.text;
          const backing = `_${name}`;
          const { tsType, sync } = mapSyncMethod(info.kind);
          const fieldId = registry.id(name, mapKindCode(info.kind));

          member.decorators = member.decorators.filter((d) => d !== info.dec);
          member.name.text = backing;

          const getter = parseMember(
            source,
            stmt,
            `get ${name}(): ${tsType} { return this.${backing}; }`
          );
          const setter = parseMember(
            source,
            stmt,
            `set ${name}(v: ${tsType}) { this.${backing} = v; this.${sync}(${fieldId}, v, ${info.reliable}); }`
          );

          if (getter) {
            getter.flags |= CommonFlags.Get | CommonFlags.Public;
            generated.push(getter);
          }
          if (setter) {
            setter.flags |= CommonFlags.Set | CommonFlags.Public;
            generated.push(setter);
          }
          syncAllLines.push(`this.${sync}(${fieldId}, this.${backing}, ${info.reliable});`);
        }

        if (generated.length > 0) {
          for (const g of generated) stmt.members.push(g);
          const syncAll = parseMember(
            source,
            stmt,
            `_syncAll(): void { super._syncAll(); ${syncAllLines.join(" ")} }`
          );
          if (syncAll) stmt.members.push(syncAll);
        }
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
      const injected = parseStatements(
        source,
        `import { Reader, mountRoom as __cygMount, _registerSchemaDesc as __cygRegisterSchema } from "${cygImportPath}";
         ${schemaCall}
         __cygMount(new ${roomClassName}());
         export { alloc, on_create, on_join, on_drop, on_reconnect, on_tick, on_input, on_leave, on_dispose } from "${cygImportPath}";`
      );
      for (const s of injected) source.statements.push(s);
    }
  }
}
