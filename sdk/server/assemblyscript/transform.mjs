import { Transform } from "/home/das/.nvm/versions/node/v22.23.2/lib/node_modules/assemblyscript/dist/transform.js";
import {
  CommonFlags,
  Node,
  NodeKind,
  Parser,
  Source,
  SourceKind,
  Tokenizer,
} from "/home/das/.nvm/versions/node/v22.23.2/lib/node_modules/assemblyscript/dist/assemblyscript.js";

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
      return { tsType: "i32", sync: "_syncI32" };
    case "bool":
    case "boolean":
      return { tsType: "bool", sync: "_syncBool" };
    default:
      throw new Error(`Unsupported @type("${kind}") in Schema class`);
  }
}

function mapReaderMethod(typeNode) {
  if (!typeNode || !typeNode.name || !typeNode.name.identifier) return null;
  switch (typeNode.name.identifier.text) {
    case "f32":
      return "f32()";
    case "i32":
      return "i32()";
    case "u32":
      return "u32()";
    case "u8":
      return "u8()";
    case "bool":
      return "bool()";
    case "string":
      return "str()";
    default:
      return null;
  }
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
    const fnExpr = node.args[1];
    const decl = fnExpr.declaration;
    const sig = decl && decl.signature;
    if (sig && sig.parameters && sig.parameters.length >= 2) {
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

      // Replace `this` inside callback body with `__cygRoom`
      const usedThis = enclosingClassName ? replaceThisInNode(decl.body, "__cygRoom") : false;

      // Rewrite entire callback as `(client: Client, __cygReader: Reader, __cygRoomArg: Room): void => { ... }`
      const rawParamName = msgTypeName ? "__cygReader" : msgParamName;
      const newFnStmt = parseStatements(
        source,
        `const __tmp = (${clientParam}: Client, ${rawParamName}: Reader, __cygRoomArg: Room): void => {};`
      )[0];
      const newFnExpr = newFnStmt.declarations[0].initializer;
      newFnExpr.declaration.body = decl.body;
      node.args[1] = newFnExpr;

      // Prepend `const msg = MoveMsg._decode(__cygReader);` and `const __cygRoom = __cygRoomArg as ArenaRoom;`
      const prefix = [];
      if (msgTypeName) {
        messageClassesNeeded.add(msgTypeName);
        const decodeVar = parseStatements(
          source,
          `const ${msgParamName} = ${msgTypeName}._decode(__cygReader);`
        )[0];
        prefix.push(decodeVar);
      }
      if (usedThis && enclosingClassName) {
        const roomVar = parseStatements(
          source,
          `const __cygRoom = __cygRoomArg as ${enclosingClassName};`
        )[0];
        prefix.push(roomVar);
      }
      if (prefix.length > 0 && newFnExpr.declaration.body && Array.isArray(newFnExpr.declaration.body.statements)) {
        newFnExpr.declaration.body.statements.unshift(...prefix);
      }
    }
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
    for (const source of parser.sources) {
      if (source.isLibrary) continue;

      const messageClassesNeeded = new Set();
      const classesByName = new Map();
      let roomClassName = null;
      let cygImportPath = null;

      for (const stmt of source.statements) {
        if (stmt.kind === NodeKind.Import && stmt.path && stmt.path.value.endsWith("cyg")) {
          cygImportPath = stmt.path.value;
          if (stmt.declarations) {
            stmt.declarations = stmt.declarations.filter(
              (d) => !(d.foreignName && d.foreignName.text === "type")
            );
          }
        }
        if (stmt.kind !== NodeKind.ClassDeclaration) continue;
        classesByName.set(stmt.name.text, stmt);

        if (
          stmt.extendsType &&
          stmt.extendsType.name &&
          stmt.extendsType.name.identifier &&
          stmt.extendsType.name.identifier.text === "Room"
        ) {
          roomClassName = stmt.name.text;
          // Remove `export` from Room class to avoid AS235 warning
          stmt.flags &= ~CommonFlags.Export;
          rewriteOnMessageCalls(stmt, roomClassName, source, messageClassesNeeded);
        }

        // @type(...) fields -> getters/setters + `_syncAll()`
        let nextFieldId = 0;
        const generated = [];
        const syncAllLines = [];

        for (const member of stmt.members) {
          if (member.kind !== NodeKind.FieldDeclaration) continue;
          const info = getTypeDecoratorArgs(member);
          if (!info) continue;

          const name = member.name.text;
          const backing = `_${name}`;
          const fieldId = nextFieldId++;
          const { tsType, sync } = mapSyncMethod(info.kind);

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

      // Generate `static _decode(r: Reader): MsgClass` for any message class used in onMessage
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

      // Auto-mount Room and export WASM hooks in entry file
      if (roomClassName && cygImportPath && source.sourceKind === SourceKind.UserEntry) {
        const injected = parseStatements(
          source,
          `import { Reader, mountRoom as __cygMount } from "${cygImportPath}";
           __cygMount(new ${roomClassName}());
           export { alloc, on_create, on_join, on_tick, on_input, on_leave, on_dispose } from "${cygImportPath}";`
        );
        for (const s of injected) source.statements.push(s);
      }
    }
  }
}
