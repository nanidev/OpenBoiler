// OpenBoiler UI - Sources view wiring: source CRUD form (with the third-party
// trust gate), invite-link pre-fill, feed preview/preflight, local-feed developer
// workflow, the feed authoring wizard, one-command release bundle builder, and
// "Verify & Test Feed" dry-run. Pure DOM/IPC adapters; all verification
// logic lives in boiler-core behind the Tauri commands.
import { state, actions, $, escapeHtml, toast, isBundledSeedSource, isDemoSource } from "./core.js";

const { invoke } = window.__TAURI__.core;

// ---------- Sources list rendering (moved out of app.js to keep the module DAG acyclic) ----------

export function renderSources() {
  $("sources-list").innerHTML = state.sources.map((s) => `
    <div class="row">
      <div class="grow">
        <h3>${escapeHtml(s.name)} ${s.enabled ? '<span class="pill green">enabled</span>' : '<span class="pill amber">disabled</span>'} ${s.is_default ? '<span class="pill">default</span>' : ""} ${isBundledSeedSource(s.source_id) ? '<span class="pill amber" title="Bundled offline seed catalog — no network required">bundled seed</span>' : isDemoSource(s.manifest_url) ? '<span class="pill amber" title="Placeholder URL — demo/fixture data only">demo</span>' : ""}</h3>
        <div class="meta">${escapeHtml(s.source_id)} · ${escapeHtml(s.manifest_url)}</div>
        ${(s.extra_pubkey_ed25519 || []).length ? `<div class="meta">extra trusted keys: ${s.extra_pubkey_ed25519.length}</div>` : ""}
        ${s.license ? `<div class="meta">license: ${escapeHtml(s.license)}${s.redistribution ? ` · redistribution: ${escapeHtml(s.redistribution)}` : ""}</div>` : ""}
      </div>
      <button class="btn secondary" data-toggle-source="${escapeHtml(s.source_id)}" data-enable="${!s.enabled}">${s.enabled ? "Disable" : "Enable"}</button>
      ${s.is_default ? "" : `<button class="btn danger" data-delete-source="${escapeHtml(s.source_id)}">Delete</button>`}
    </div>`).join("");

  $("sources-list").querySelectorAll("[data-toggle-source]").forEach((b) => b.addEventListener("click", async () => {
    try { state.sources = await invoke("set_source_enabled", { sourceId: b.dataset.toggleSource, enabled: b.dataset.enable === "true" }); renderSources(); }
    catch (e) { toast(String(e), "error"); }
  }));
  $("sources-list").querySelectorAll("[data-delete-source]").forEach((b) => b.addEventListener("click", async () => {
    try { state.sources = await invoke("delete_source", { sourceId: b.dataset.deleteSource }); renderSources(); toast(`Deleted ${b.dataset.deleteSource}`, "success"); }
    catch (e) { toast(String(e), "error"); }
  }));
}

// app.js's renderAll() re-renders the Sources view through this hook instead of
// importing this module directly.
actions.renderSources = renderSources;

$("source-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  // Third-party feed trust gate: show the warning and require explicit confirmation.
  let warning = "Third-party feeds are UNTRUSTED until verified.";
  try { warning = await invoke("third_party_feed_warning"); } catch (_) { /* keep default */ }
  if (!window.confirm(warning + "\n\nAdd this untrusted source anyway?")) return;
  const extra = $("src-extra-keys").value.split(",").map((s) => s.trim()).filter(Boolean);
  try {
    state.sources = await invoke("upsert_source", { source: {
      sourceId: $("src-id").value.trim(),
      name: $("src-name").value.trim(),
      manifestUrl: $("src-url").value.trim(),
      pubkeyEd25519: $("src-pubkey").value.trim(),
      extraPubkeyEd25519: extra,
    } });
    e.target.reset();
    $("src-preview-result").hidden = true;
    renderSources();
    toast("Source saved", "success");
  } catch (err) { toast(String(err), "error"); }
});

// Paste a boiler://add-source invite link or JSON/key-value snippet. This only
// pre-fills the form fields — saving still requires review + trust confirmation.
$("src-invite-btn").addEventListener("click", async () => {
  const status = $("src-invite-status");
  const input = $("src-invite").value.trim();
  if (!input) { status.textContent = "Paste a boiler://add-source link or snippet first."; return; }
  try {
    const invite = await invoke("parse_feed_invite_command", { input });
    if (invite.source_id) $("src-id").value = invite.source_id;
    if (invite.name) $("src-name").value = invite.name;
    $("src-url").value = invite.manifest_url || "";
    $("src-pubkey").value = invite.pubkey_ed25519 || "";
    status.textContent = "Fields filled — review them, then use Test & Preview before saving.";
  } catch (err) {
    status.textContent = String(err);
  }
});

// Preflight check: fetch + Ed25519-verify the manifest without saving anything.
$("src-preview-btn").addEventListener("click", async () => {
  const status = $("src-preview-status");
  const out = $("src-preview-result");
  const url = $("src-url").value.trim();
  const key = $("src-pubkey").value.trim();
  if (!url || !key) { status.textContent = "Enter the manifest URL and public key first."; return; }
  status.textContent = "Testing…";
  out.hidden = true;
  try {
    const p = await invoke("preview_feed", { manifestUrl: url, pubkeyEd25519: key });
    const lines = [
      `\u2713 Signature verified (Ed25519)`,
      `Feed: ${p.name || "(unnamed)"}${p.source_id ? `  [id: ${p.source_id}]` : ""}`,
      `Games: ${p.total_games} total · ${p.games_for_host_os} support your OS (${p.host_os})`,
    ];
    if (p.games_for_host_os === 0) lines.push("\u26a0 No games target this OS — install will find nothing here.");
    for (const w of p.trust_warnings || []) lines.push(`\u26a0 ${w}`);
    out.textContent = lines.join("\n");
    out.hidden = false;
    status.textContent = "Preview OK";
  } catch (err) {
    status.textContent = "\u2717 Preview failed";
    out.textContent = String(err);
    out.hidden = false;
  }
});

// Developer workflow: pick a local repo-v1.json and preview it without saving.
// Unsigned scaffolds preview with an explicit warning instead of failing.
$("src-local-feed-btn").addEventListener("click", async () => {
  const status = $("src-preview-status");
  const out = $("src-preview-result");
  let path = "";
  try {
    path = await invoke("pick_path", { title: "Select repo-v1.json", mode: "file" });
  } catch (err) { toast(String(err), "error"); return; }
  if (!path) return; // dialog cancelled
  status.textContent = "Testing local file…";
  out.hidden = true;
  try {
    const p = await invoke("preview_local_feed", { manifestPath: path, pubkeyEd25519: "" });
    const lines = [
      `Feed: ${p.name || "(unnamed)"}${p.source_id ? `  [id: ${p.source_id}]` : ""}`,
      `Games: ${p.total_games} total · ${p.games_for_host_os} support your OS (${p.host_os})`,
    ];
    if (p.games_for_host_os === 0) lines.push("\u26a0 No games target this OS — install will find nothing here.");
    for (const w of p.trust_warnings || []) lines.push(`\u26a0 ${w}`);
    out.textContent = lines.join("\n");
    out.hidden = false;
    status.textContent = "Local preview OK";
  } catch (err) {
    status.textContent = "\u2717 Local preview failed";
    out.textContent = String(err);
    out.hidden = false;
  }
});

$("import-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const pubkey = $("import-pubkey").value.trim();
  try {
    const snap = await invoke("import_catalog_file", { path: $("import-path").value.trim(), pubkeyB64: pubkey || null });
    state.snapshots.push(snap);
    actions.switchView("catalog");
    toast(snap.source.games.length + (snap.source.games.length === 1 ? " game" : " games") + (snap.games[0]?.signature_verified ? " imported & verified" : " imported as UNVERIFIED demo data"), snap.games[0]?.signature_verified ? "success" : "error");
  } catch (err) { toast(String(err), "error"); }
});

// ---------- feed authoring wizard ----------

$("feed-wizard-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const status = $("fw-status");
  try {
    const dir = $("fw-dir").value.trim();
    const sourceId = $("fw-source-id").value.trim();
    const name = $("fw-name").value.trim() || null;
    const info = await invoke("scaffold_feed", { destDir: dir, sourceId, name });
    status.textContent = `Scaffolded ${info.manifest_path} + README.md in ${dir}. Next: generate a key, then sign.`;
  } catch (err) { toast(String(err), "error"); }
});

$("fw-keygen").addEventListener("click", async () => {
  const status = $("fw-status");
  try {
    const dir = $("fw-dir").value.trim();
    const seedPath = dir ? `${dir.replace(/[\\/]+$/, "")}/feed-private-seed.b64` : null;
    const info = await invoke("generate_feed_key", { savePrivateTo: seedPath });
    $("fw-pubkey").value = info.public_key_b64 || "";
    status.textContent = `Ed25519 keypair generated. Public key shown above — publish it with your feed.${info.private_seed_path ? ` Private seed saved to ${info.private_seed_path} (never commit this file).` : ""}`;
  } catch (err) { toast(String(err), "error"); }
});

$("fw-sign").addEventListener("click", async () => {
  const status = $("fw-status");
  try {
    const dir = $("fw-dir").value.trim();
    if (!dir) throw new Error("Scaffold the feed folder first.");
    const manifestPath = `${dir.replace(/[\\/]+$/, "")}/repo-v1.json`;
    const seedPath = `${dir.replace(/[\\/]+$/, "")}/feed-private-seed.b64`;
    const info = await invoke("sign_feed_manifest", { manifestPath, privateKeyB64: null, privateSeedFile: seedPath });
    status.textContent = `Signed and self-verified: ${info.signed_path}. Publish repo-v1.signed.json + your public key; consumers verify the Ed25519 signature before trusting any entry.`;
  } catch (err) { toast(String(err), "error"); }
});

// ---------- one-command release bundle + feed verification ----------

function renderCheckList(el, checks) {
  el.classList.remove("hidden");
  el.textContent = "";
  for (const c of checks || []) {
    const line = document.createElement("div");
    line.className = c.ok ? "check ok" : "check fail";
    line.textContent = `${c.ok ? "\u2713" : "\u2717"} ${c.name}: ${c.detail}`;
    el.appendChild(line);
  }
}

$("fw-bundle-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const report = $("fw-report");
  try {
    const dir = $("fw-dir").value.trim();
    const sourceId = $("fw-source-id").value.trim() || "my-feed";
    const files = $("fwb-artifacts").value.split(/\r?\n/).map((s) => s.trim()).filter(Boolean);
    if (!files.length) throw new Error("Add at least one release file path.");
    const baseUrl = $("fwb-base-url").value.trim();
    const magnet = $("fwb-magnet").value.trim();
    // Optional cover thumbnail: remote art must be https:// (matches the
    // backend validation); empty falls back to deterministic SVG artwork.
    const coverUrl = $("fwb-cover-url") ? $("fwb-cover-url").value.trim() : "";
    if (coverUrl && !/^https:\/\//i.test(coverUrl)) {
      throw new Error("Cover Thumbnail URL must start with https://");
    }
    const options = {
      source_id: sourceId,
      game_id: $("fwb-game-id").value.trim(),
      title: $("fwb-title").value.trim(),
      version: $("fwb-version").value.trim(),
      name: $("fw-name").value.trim() || null,
      artifacts: files.map((f) => ({ file_path: f })),
      base_url: baseUrl || null,
      cover_url: coverUrl || null,
      magnet_uri: magnet || null,
      out_dir: dir || null,
    };
    // Reuse the wizard key when step 2 already saved a seed beside the manifest.
    if (dir) {
      const seedPath = `${dir.replace(/[\\/]+$/, "")}/feed-private-seed.b64`;
      options.private_seed_file = seedPath;
    }
    const info = await invoke("publish_feed_bundle", { options });
    report.classList.remove("hidden");
    renderCheckList(report, info.checks);
    // Copyable one-click invite link (recipients paste it into Add Source;
    // it only pre-fills the form — they still confirm third-party trust).
    const manifestUrl = baseUrl ? `${baseUrl.replace(/\/+$/, "")}/repo-v1.json` : "https://REPLACE-WITH-HOST/repo-v1.json";
    let shareLink = "";
    try {
      const q = new URLSearchParams({ url: manifestUrl, key: info.public_key_b64 });
      if (options.name) q.set("name", options.name);
      shareLink = `boiler://add-source?${q.toString()}`;
    } catch (_) { /* non-fatal */ }
    const summary = document.createElement("div");
    summary.className = "meta";
    summary.textContent =
      `Bundle ready in ${info.out_dir} — publish manifest_path + checksums. ` +
      (shareLink ? `\nShare link: ${shareLink}` : "") +
      `\nPublic key (share this): ${info.public_key_b64}\nFingerprint: ${info.fingerprint}` +
      (info.private_seed_path ? `\nPrivate seed saved to ${info.private_seed_path} — NEVER commit or share this file.` : "");
    report.prepend(summary);
    toast(info.all_ok !== false ? "Release bundle built and self-verified" : "Bundle built with warnings", info.all_ok !== false ? "success" : "error");
  } catch (err) { toast(String(err), "error"); }
});

$("vf-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const out = $("vf-results");
  try {
    const checks = await invoke("verify_feed_bundle", {
      manifestPath: $("vf-path").value.trim(),
      pubkeyB64: $("vf-pubkey").value.trim() || null,
    });
    renderCheckList(out, checks);
    const allOk = (checks || []).every((c) => c.ok);
    toast(allOk ? "Feed verified — safe to publish" : "Feed has failing checks", allOk ? "success" : "error");
  } catch (err) {
    out.classList.remove("hidden");
    out.textContent = `\u2717 verify failed: ${err}`;
    toast(String(err), "error");
  }
});
