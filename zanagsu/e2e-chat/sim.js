// zanagsu e2e-chat: applies the bridge's stdout events (out.jsonl) to a copy
// of the app's transcript model (crates/core/src/transcript.rs: message_start/
// update/end, the kept message a late record replaces, tools, agent_settled)
// and reports, for each needle, when it showed, when it vanished and how many
// times it is in the final chat. The last line is a JSON summary the e2e reads.
//
//   node sim.js out.jsonl trace.log NEEDLE...
// Stamps come from trace.log (one line per emitted event, same order); events
// written in the same millisecond are painted once, like the app's batch.
const fs = require("fs");
const [file, trace, ...needles] = process.argv.slice(2);
const items = [];
let streaming = null;
let kept = null;
const settles = [];
const lines = fs.readFileSync(file, "utf8").split("\n").filter(Boolean);
const tss = fs.existsSync(trace)
  ? fs.readFileSync(trace, "utf8").split("\n").filter(Boolean).map((l) => +l.split(" ")[0])
  : [];
const parse = (c) =>
  (Array.isArray(c) ? c : []).map((b) =>
    b.type === "text" ? { t: "text", s: b.text } : b.type === "thinking" ? { t: "thinking", s: b.thinking } : { t: "call" },
  );
const vis = () =>
  items.filter((i) => i.kind === "assistant").flatMap((i) => i.blocks.filter((b) => b.t === "text").map((b) => b.s));
const st = {};
needles.forEach((n) => (st[n] = { first: null, gone: [], back: [], shown: false, most: 0 }));
lines.forEach((l, n) => {
  let e;
  try {
    e = JSON.parse(l);
  } catch {
    return;
  }
  const ts = tss[n] || n;
  const nextTs = tss[n + 1] || -1;
  switch (e.type) {
    case "message_start":
      if (e.message.role === "user") {
        const c = e.message.content;
        items.push({ kind: "user", text: typeof c === "string" ? c : JSON.stringify(c) });
      } else if (e.message.role === "assistant") {
        if (e.message.replacesKept === true && kept != null && items[kept] && items[kept].kind === "assistant") {
          streaming = kept;
        } else {
          items.push({ kind: "assistant", blocks: parse(e.message.content) });
          streaming = items.length - 1;
        }
        kept = null;
      }
      break;
    case "message_update": {
      if (streaming == null) break;
      const b = items[streaming].blocks;
      const u = e.assistantMessageEvent;
      const i = u.contentIndex || 0;
      const ensure = (v) => {
        while (b.length <= i) b.push({ t: "call" });
        b[i] = v;
      };
      if (u.type === "text_start") ensure({ t: "text", s: "" });
      else if (u.type === "thinking_start") ensure({ t: "thinking", s: "" });
      else if (u.type === "toolcall_start") ensure({ t: "call" });
      else if (u.type === "text_delta") {
        if (b[i] && b[i].t === "text") b[i].s += u.delta || "";
        else ensure({ t: "text", s: u.delta || "" });
      } else if (u.type === "text_end") ensure({ t: "text", s: u.content || "" });
      else if (u.type === "thinking_end") ensure({ t: "thinking", s: u.content || "" });
      break;
    }
    case "message_end":
      if (e.message.role === "notice") {
        items.push({ kind: "notice", text: e.message.content });
        break;
      }
      if (e.message.role !== "assistant" || streaming == null) break;
      items[streaming].blocks = parse(e.message.content);
      if (e.message.kept === true) kept = streaming;
      streaming = null;
      break;
    case "tool_execution_start":
      items.push({ kind: "tool", name: e.toolName });
      break;
    case "agent_settled":
      streaming = null;
      settles.push({ ts, durationMs: e.durationMs ?? null, items: items.length });
      break;
    case "turn_duration":
      if (settles.length) settles[settles.length - 1].durationMs = e.durationMs;
      break;
    case "session_replaced":
      items.length = 0;
      streaming = null;
      kept = null;
      (e.messages || []).forEach((m) =>
        items.push({ kind: m.role, blocks: parse(m.content), text: typeof m.content === "string" ? m.content : "" }),
      );
      break;
  }
  if (nextTs === ts) return; // same write: the app paints once
  const v = vis().join("\n");
  for (const k of needles) {
    const s = st[k];
    const now = v.includes(k);
    s.most = Math.max(s.most, vis().filter((t) => t.includes(k)).length);
    if (now && !s.shown) {
      if (s.first == null) s.first = ts;
      else s.back.push(ts);
    }
    if (!now && s.shown) s.gone.push(ts);
    s.shown = now;
  }
});
const summary = { needles: {}, emptyAssistant: 0, users: [], settles, items: [] };
for (const k of needles) {
  const s = st[k];
  const count = vis().filter((t) => t.includes(k)).length;
  summary.needles[k] = { first: s.first, gone: s.gone, back: s.back, count, most: s.most };
  console.log(`${k}: first=${s.first} gone=[${s.gone}] back=[${s.back}] final_count=${count} most=${s.most}`);
}
console.log("final items:");
items.forEach((i, n) => {
  const desc =
    i.kind === "assistant"
      ? i.blocks.map((b) => b.t + (b.t === "text" ? ":" + JSON.stringify(b.s.slice(0, 40)) : "")).join(" | ")
      : (i.text || i.name || "").toString().slice(0, 50);
  console.log(`  ${n} ${i.kind} ${desc}`);
  summary.items.push(`${i.kind} ${desc}`);
  if (i.kind === "assistant" && !i.blocks.some((b) => b.t === "call" || (b.s || "").trim())) summary.emptyAssistant++;
  if (i.kind === "user") summary.users.push(i.text);
});
console.log("turn ends:", JSON.stringify(settles));
console.log("SUMMARY " + JSON.stringify(summary));
