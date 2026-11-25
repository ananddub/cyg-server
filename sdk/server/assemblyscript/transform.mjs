import { Transform } from "/home/das/.nvm/versions/node/v22.23.2/lib/node_modules/assemblyscript/dist/transform.js";
import {
  CommonFlags,
  NodeKind,
  Parser,
  Source,
  SourceKind,
  Tokenizer,
} from "/home/das/.nvm/versions/node/v22.23.2/lib/node_modules/assemblyscript/dist/assemblyscript.js";

function parseMember(sourcePath, classDecl, code) {
  const src = new Source(SourceKind.User, sourcePath, code);
  const tn = new Tokenizer(src);
  const p = new Parser();
  tn.next();
  return p.parseClassMember(tn, classDecl);
}

function getTypeDecoratorArgs(member) {
  if (!member.decorators || member.decorators.length === 0) return null;
  for (const dec of member.decorators) {
    if (dec.name && dec.name.text === "type" && dec.args && dec.args.length >= 1) {
      const kindNode = dec.args[0];
      const kind = kindNode.value;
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

export default class CygSchemaTransform extends Transform {
  afterParse(parser) {
    for (const source of parser.sources) {
      if (source.isLibrary) continue;
      for (const stmt of source.statements) {
        if (stmt.kind !== NodeKind.ClassDeclaration) continue;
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

          // Remove @type(...) decorator and rename backing field.
          member.decorators = member.decorators.filter((d) => d !== info.dec);
          member.name.text = backing;

          const getter = parseMember(
            source.normalizedPath,
            stmt,
            `get ${name}(): ${tsType} { return this.${backing}; }`
          );
          const setter = parseMember(
            source.normalizedPath,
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
            source.normalizedPath,
            stmt,
            `_syncAll(): void { super._syncAll(); ${syncAllLines.join(" ")} }`
          );
          if (syncAll) stmt.members.push(syncAll);
        }
      }
    }
  }
}
