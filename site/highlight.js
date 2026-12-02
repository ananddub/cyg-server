/* Tiny dependency-free syntax highlighter for the docs page (Rust, TypeScript, shell, TOML).
   Wraps tokens in <span class="tk-*"> using textContent as the source, so the text of a block
   (and therefore what "Copy" copies) is unchanged. Without JS the blocks stay plain text. */
(function () {
  var W = function (s) { var o = {}; s.split(" ").forEach(function (k) { o[k] = 1; }); return o; };
  var RUST_KW = W("as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while");
  var TS_KW = W("as async await break case catch class const continue default delete do else enum export extends false finally for from function if implements import in instanceof interface let new null of private public readonly return static super switch this throw true try type typeof undefined var void while yield");
  var TS_TYPES = W("number string boolean bigint any unknown never void object Promise Map Set Array Record");
  var RUST_TYPES = W("i8 i16 i32 i64 i128 isize u8 u16 u32 u64 u128 usize f32 f64 bool str char String Vec Option Result Box");
  var SH_KW = W("if then else fi for do done while case esac in export");
  var TOML_KW = W("true false");

  function esc(s) { return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;"); }

  // Each rule: [class, regex source]. Rules are tried in order at each position (leftmost wins).
  var STR_DQ = '"(?:\\\\.|[^"\\\\\\n])*"', STR_SQ = "'(?:\\\\.|[^'\\\\\\n])*'";
  var NUM = "\\b(?:0x[0-9a-fA-F_]+|\\d[\\d_]*(?:\\.\\d+)?(?:[eE][+-]?\\d+)?(?:[iuf](?:8|16|32|64|128|size)|n)?)\\b";
  var IDENT = "[A-Za-z_$][\\w$]*";
  var LANGS = {
    rust: { rules: [
      ["com", "//[^\\n]*|/\\*[\\s\\S]*?\\*/"],
      ["attr", "#!?\\[[^\\]\\n]*\\]"],
      ["str", STR_DQ],
      ["str", "'(?:\\\\.|[^'\\\\\\n])'"],
      ["num", NUM],
      ["id", IDENT + "!?"]
    ], kw: RUST_KW, types: RUST_TYPES, macro: true },
    ts: { rules: [
      ["com", "//[^\\n]*|/\\*[\\s\\S]*?\\*/"],
      ["str", STR_DQ],
      ["str", STR_SQ],
      ["str", "`(?:\\\\.|[^`\\\\])*`"],
      ["num", NUM],
      ["id", IDENT]
    ], kw: TS_KW, types: TS_TYPES },
    sh: { rules: [
      ["com", "(?:^|(?<=\\s))#[^\\n]*"],
      ["str", STR_DQ],
      ["str", STR_SQ],
      ["attr", "(?<=\\s)--?[A-Za-z][\\w-]*"],
      ["type", "\\$\\{[^}\\n]*\\}|\\$\\w+"],
      ["num", "(?<![\\w./-])\\d+(?![\\w./-])"],
      ["id", "^[ \\t]*[A-Za-z_./][\\w./-]*|(?<=&& |\\|\\| |; )[A-Za-z_./][\\w./-]*"]
    ], kw: SH_KW, types: {}, cmd: true },
    toml: { rules: [
      ["com", "#[^\\n]*"],
      ["type", "^[ \\t]*\\[\\[?[^\\]\\n]+\\]\\]?"],
      ["attr", "^[ \\t]*[A-Za-z0-9_.-]+(?=[ \\t]*=)"],
      ["str", STR_DQ],
      ["str", STR_SQ],
      ["num", NUM],
      ["id", IDENT]
    ], kw: TOML_KW, types: {} }
  };
  Object.keys(LANGS).forEach(function (k) {
    var L = LANGS[k];
    L.re = new RegExp(L.rules.map(function (r) { return "(" + r[1] + ")"; }).join("|"), "gm");
  });

  function highlight(src, lang) {
    var L = LANGS[lang]; if (!L) return null;
    var re = L.re, out = "", last = 0, m, i;
    re.lastIndex = 0;
    while ((m = re.exec(src))) {
      if (m[0] === "") { re.lastIndex++; continue; }
      for (i = 1; i <= L.rules.length && m[i] === undefined; i++);
      var cls = L.rules[i - 1][0], t = m[0];
      if (cls === "id") {
        var w = t.replace(/^\s+/, ""), lead = t.slice(0, t.length - w.length), bare = w.replace(/!$/, "");
        var next = src.charAt(re.lastIndex);
        if (L.cmd) cls = L.kw[w] ? "kw" : "fn";
        else if (L.kw[bare]) cls = "kw";
        else if (L.types[bare] || /^[A-Z][a-z0-9]/.test(bare) || (/^[A-Z][A-Z0-9_]*$/.test(bare) && bare.length > 1 && lang === "ts")) cls = "type";
        else if (L.macro && /!$/.test(w)) cls = "fn";
        else if (next === "(") cls = "fn";
        else { continue; }
        out += esc(src.slice(last, m.index)) + lead + '<span class="tk-' + cls + '">' + esc(w) + "</span>";
        last = re.lastIndex; continue;
      }
      out += esc(src.slice(last, m.index)) + '<span class="tk-' + cls + '">' + esc(t) + "</span>";
      last = re.lastIndex;
    }
    return out + esc(src.slice(last));
  }

  function run() {
    var blocks = document.querySelectorAll("pre[data-lang] > code");
    for (var i = 0; i < blocks.length; i++) {
      var code = blocks[i], lang = code.parentNode.getAttribute("data-lang");
      try {
        var src = code.textContent, html = highlight(src, lang);
        if (html === null) continue;
        code.innerHTML = html;
        if (code.textContent !== src) { code.textContent = src; } // safety: never alter the text
        else code.classList.add("hl");
      } catch (e) { /* leave plain text */ }
    }
  }
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", run); else run();
})();
