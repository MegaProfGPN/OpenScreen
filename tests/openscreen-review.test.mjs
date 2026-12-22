// Run with Node 24 after npm ci. These tests need no WebView or Tauri process.
import test from "node:test";
import assert from "node:assert/strict";
import {
  buildRuleForDetectedApp,
  buildTabRule,
  computePreviewWidth,
  extractTabKeyword,
  findAllMatchingRulesForApp,
  openscreenBridge,
  showLiveRuleStatus,
  resolveEffectiveAudienceModeForApp as mode,
} from "../src/lib/openscreen-bridge.ts";

function app(processName, windowTitle) {
  return {
    hwnd: 1, pid: 1, processName, windowTitle, displayName: processName,
    rect: { x: 0, y: 0, width: 320, height: 180 },
    isMinimized: false, iconKey: "appWindow",
  };
}

for (const [label, separator] of [
  ["ordinary space", " "],
  ["non-breaking space", "\u00a0"],
  ["repeated spaces", "  "],
  ["zero-width space", "\u200b "],
]) {
  test("a new tab rule protects its own title with " + label, () => {
    const chrome = app("chrome.exe", "Project" + separator + "Alpha - Google Chrome");
    const keyword = extractTabKeyword(chrome.windowTitle);
    assert.ok(keyword);
    assert.equal(mode(chrome, [buildTabRule(keyword)], "blacklist"), "blur");
  });
}

test("different executable names keep distinct rule IDs", () => {
  const ids = ["My.App.exe", "My-App.exe", "My_App.exe"].map(
    (name) => buildRuleForDetectedApp(app(name, "Window"), "hide").id,
  );
  assert.equal(new Set(ids).size, ids.length);
});

test("allowing Discord does not allow a Google Docs file that mentions it", () => {
  const discord = app("Discord.exe", "Discord");
  const docs = app("chrome.exe", "Discord budget - Google Docs - Google Chrome");
  const rule = buildRuleForDetectedApp(discord, "hide", { allowlisted: true });
  assert.equal(mode(discord, [rule], "allowlist"), null);
  assert.equal(mode(docs, [rule], "allowlist"), "hide");
});

test("desktop permission and Hide use different browser policies", () => {
  const discord = app("Discord.exe", "Discord");
  const chrome = app("chrome.exe", "#general | Discord - Google Chrome");
  const desktop = buildRuleForDetectedApp(discord, "hide", { allowlisted: true });
  assert.equal(mode(chrome, [desktop], "blacklist"), "hide");
  assert.equal(mode(chrome, [desktop], "allowlist"), "hide");
  const allowed = buildRuleForDetectedApp(chrome, "hide", { allowlisted: true });
  assert.equal(mode(chrome, [desktop, allowed], "allowlist"), null);
});

test("rule IDs stay in sync with the Rust migration fixtures", () => {
  assert.equal(buildRuleForDetectedApp(app("My.App.exe", "A"), "hide").id, "app-~6d792e617070");
  assert.equal(buildRuleForDetectedApp(app("My-App.exe", "B"), "hide").id, "app-~6d792d617070");
  assert.equal(buildRuleForDetectedApp(app("Code.exe", "C"), "hide").id, "app-code");
});

test("only a live, open, unfrozen output can show live visibility labels", () => {
  const live = { live: true, panicBlackout: false, screenFrozen: false, safeScreenOpen: true };
  assert.equal(showLiveRuleStatus(live), true);
  for (const key of Object.keys(live)) {
    assert.equal(showLiveRuleStatus({ ...live, [key]: !live[key] }), false);
  }
});

test("mock bridge preserves explicit opt-outs but initializes newly allowed apps to Hide", async () => {
  const existing = app("Old.exe", "Old");
  const fresh = app("New.exe", "New");
  await openscreenBridge.setStrategy("blacklist");
  await openscreenBridge.upsertRule(buildRuleForDetectedApp(existing, "cover", { enabled: false }));
  await openscreenBridge.setStrategy("allowlist");
  for (const target of [existing, fresh]) {
    const r = buildRuleForDetectedApp(target, "blur", { allowlisted: true });
    await openscreenBridge.upsertRule(r);
    await openscreenBridge.toggleRule(r.id);
  }
  await openscreenBridge.setStrategy("blacklist");
  const { rules } = await openscreenBridge.getSnapshot();
  assert.equal(mode(existing, rules, "blacklist"), null);
  assert.equal(mode(fresh, rules, "blacklist"), "hide");
});

test("Show only keeps a denied browser hidden despite a matching Blur tab", () => {
  const browser = app("chrome.exe", "Notes - Google Chrome");
  const tab = buildTabRule("Notes", "blur");
  const allowed = buildRuleForDetectedApp(browser, "hide", { allowlisted: true });
  assert.equal(mode(browser, [tab], "allowlist"), "hide");
  assert.equal(mode(browser, [tab, allowed], "allowlist"), "blur");
  assert.equal(mode(browser, [tab], "blacklist"), "blur");
});

test("unidentified processes always stay hidden even with a stale grant", () => {
  const unknown = app("UNKNOWN.EXE", "Notes");
  const stale = buildRuleForDetectedApp(unknown, "blur", { allowlisted: true });
  assert.equal(mode(unknown, [], "blacklist"), "hide");
  assert.equal(mode(unknown, [stale], "allowlist"), "hide");
});

test("Show only does not grant other executables with a shared prefix", () => {
  const editor = app("Code.exe", "Editor");
  const rule = buildRuleForDetectedApp(editor, "hide", { allowlisted: true });
  for (const name of ["Code-private.exe", "Code.alpha.exe", "Code_test.exe", "Code demo.exe"]) {
    const other = app(name, "Notes");
    assert.equal(mode(other, [rule], "allowlist"), "hide");
    assert.deepEqual(findAllMatchingRulesForApp(other, [rule], true), []);
  }
  assert.equal(mode(editor, [rule], "allowlist"), null);
});

test("Show only retains the Zoom and Store aliases", () => {
  for (const [exe, alias] of [["Zoom.exe", "CptHost.exe"], ["WhatsApp.exe", "WhatsApp.Root.exe"]]) {
    const rule = buildRuleForDetectedApp(app(exe, "Chat"), "hide", { allowlisted: true });
    assert.equal(mode(app(alias, "Chat"), [rule], "allowlist"), null);
  }
});

test("unscoped App title does not mark an unrelated desktop document as protected", () => {
  const editor = app("Code.exe", "Budget.txt");
  const rule = { ...buildRuleForDetectedApp(editor, "hide"), matchProcess: null, matchTitleContains: "budget" };
  assert.equal(mode(editor, [rule], "blacklist"), null);
  assert.deepEqual(findAllMatchingRulesForApp(editor, [rule]), []);
  assert.equal(mode(app("chrome.exe", "Budget - Google Chrome"), [rule], "blacklist"), "hide");
});

test("a disabled rule does not own a different executable's row", () => {
  const editor = app("Code.exe", "Editor");
  const other = app("Code-private.exe", "Other");
  const rule = buildRuleForDetectedApp(editor, "hide", { enabled: false });
  assert.deepEqual(findAllMatchingRulesForApp(other, [rule]), []);
  assert.deepEqual(findAllMatchingRulesForApp(editor, [rule]), [rule]);
});

test("preview width stays sharp for compact, expanded, maximized, and HiDPI displays", () => {
  assert.equal(computePreviewWidth(false, false, 1), 960);
  assert.equal(computePreviewWidth(false, false, 1.5), 960);
  assert.equal(computePreviewWidth(false, false, 2), 1280);
  assert.equal(computePreviewWidth(true, false, 1), 1600);
  assert.equal(computePreviewWidth(true, false, 1.5), 1920);
  assert.equal(computePreviewWidth(true, true, 1), 1920);
});
