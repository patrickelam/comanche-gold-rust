//! Built-in first-run page served when no web bundle (`web/dist`) is
//! present — e.g. a server built and run without Node. Mirrors the SPA
//! `Gate` view: setup-status check, optional PFF upload, admin password
//! creation (first run only), then login. Once a session exists the page
//! shows a minimal ready/status panel; the full console still requires
//! the built SPA.

use axum::http::{Method, StatusCode};
use axum::response::{Html, IntoResponse, Response};

/// Fallback for every unmatched route when the SPA bundle is absent.
/// GET/HEAD receive the setup page; other methods get 405.
pub async fn page(method: Method) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    Html(PAGE).into_response()
}

const PAGE: &str = r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Comanche Gold Server</title>
<style>
  body { background:#171717; color:#d4d4d4; font:14px/1.5 system-ui,sans-serif;
         display:flex; justify-content:center; padding:4rem 1rem; }
  .card { width:100%; max-width:28rem; background:#262626; border:1px solid #404040;
          border-radius:8px; padding:1.5rem; }
  h1 { color:#34d399; font-size:1.15rem; margin:0 0 1rem; }
  input[type=password], input[type=file] { width:100%; box-sizing:border-box;
    background:#262626; border:1px solid #404040; border-radius:6px;
    padding:.5rem .75rem; color:#e5e5e5; margin-bottom:.6rem; font:inherit; }
  button { width:100%; background:#059669; color:#fff; border:0; border-radius:6px;
           padding:.55rem; font:inherit; font-weight:600; cursor:pointer; }
  button:disabled { opacity:.5; cursor:default; }
  .drop { display:block; border:2px dashed #525252; border-radius:6px;
          padding:1rem; text-align:center; margin-bottom:.6rem; cursor:pointer; }
  .drop.over { border-color:#10b981; background:#052e22; }
  .ok { color:#34d399; } .err { color:#f87171; } .dim { color:#737373; font-size:.8rem; }
  code { background:#171717; padding:.1rem .35rem; border-radius:4px; }
  .hidden { display:none; }
</style>
</head>
<body>
<div class="card">
  <h1>Comanche Gold Server</h1>
  <div id="setupView" class="hidden">
    <div id="assetBox">
      <p>Retail archives not found. Place <code>Cgold.pff</code> and
      <code>Resource.pff</code> from your game install:</p>
      <label class="drop" id="dropCgold">Cgold.pff — drop file or click
        <input type="file" id="fileCgold" class="hidden"></label>
      <label class="drop" id="dropResource">Resource.pff — drop file or click
        <input type="file" id="fileResource" class="hidden"></label>
      <div id="uploadStatus" class="dim"></div>
    </div>
    <p class="dim" style="margin-top:1rem">First run: choose an admin password
    (8+ characters). This can only be set once.</p>
    <input type="password" id="pw" placeholder="Admin password" autocomplete="new-password">
    <input type="password" id="pw2" placeholder="Confirm password" autocomplete="new-password">
    <button id="setupBtn">Complete setup</button>
  </div>
  <div id="loginView" class="hidden">
    <input type="password" id="lpw" placeholder="Admin password" autocomplete="current-password">
    <button id="loginBtn">Log in</button>
  </div>
  <div id="readyView" class="hidden">
    <p class="ok">Server ready.</p>
    <p class="dim" id="readyDetail"></p>
    <p class="dim">The full web console requires the SPA bundle
    (<code>cd server/web &amp;&amp; npm ci &amp;&amp; npm run build</code>).</p>
    <button id="logoutBtn" style="margin-top:1rem">Log out</button>
  </div>
  <p id="msg" class="dim" style="margin-top:.8rem"></p>
</div>
<script>
const $ = (id) => document.getElementById(id);
const msg = (t, cls) => { const m=$("msg"); m.textContent=t; m.className=cls||"dim"; };
const show = (id) => ["setupView","loginView","readyView"].forEach(v=>$(v).classList.toggle("hidden", v!==id));

async function status(){ const r=await fetch("/api/setup/status"); return r.json(); }

function wireDrop(kind, dropId, fileId){
  const drop=$(dropId), file=$(fileId);
  ["dragover","dragenter"].forEach(ev=>drop.addEventListener(ev,e=>{e.preventDefault();drop.classList.add("over")}));
  ["dragleave","drop"].forEach(ev=>drop.addEventListener(ev,e=>{e.preventDefault();drop.classList.remove("over")}));
  drop.addEventListener("drop",e=>{const f=e.dataTransfer.files[0]; if(f) upload(kind,f.name,f);});
  file.addEventListener("change",()=>{const f=file.files[0]; file.value=""; if(f) upload(kind,f.name,f);});
}
async function upload(kind,name,file){
  msg(`Uploading ${name}…`);
  const r=await fetch(`/api/setup/assets/${kind}`,{method:"POST",body:file});
  const j=await r.json().catch(()=>({}));
  if(r.ok){ msg(`${name} uploaded.`); render(); }
  else msg(j.error||`upload failed (${r.status})`,"err");
}
wireDrop("cgold","dropCgold","fileCgold");
wireDrop("resource","dropResource","fileResource");

async function render(){
  const s=await status();
  $("assetBox").classList.toggle("hidden", s.assets_present);
  if(s.needs_password) show("setupView");
  else show("loginView");
}

$("setupBtn").onclick=async()=>{
  const p=$("pw").value;
  if(p.length<8) return msg("Password must be at least 8 characters","err");
  if(p!==$("pw2").value) return msg("Passwords do not match","err");
  $("setupBtn").disabled=true;
  const r=await fetch("/api/setup",{method:"POST",headers:{"Content-Type":"application/json"},body:JSON.stringify({password:p})});
  const j=await r.json().catch(()=>({}));
  $("setupBtn").disabled=false;
  if(r.ok){ msg("Admin password saved — log in below."); render(); }
  else msg(j.error||"setup failed","err");
};

$("loginBtn").onclick=async()=>{
  $("loginBtn").disabled=true;
  const r=await fetch("/api/auth/login",{method:"POST",headers:{"Content-Type":"application/json"},body:JSON.stringify({password:$("lpw").value})});
  $("loginBtn").disabled=false;
  if(r.ok){ show("readyView"); finish(); }
  else{ const j=await r.json().catch(()=>({})); msg(j.error||"login failed","err"); }
};
$("lpw").addEventListener("keydown",e=>{if(e.key==="Enter")$("loginBtn").click()});

$("logoutBtn").onclick=async()=>{await fetch("/api/auth/logout",{method:"POST"});location.reload()};

async function finish(){
  const s=await status();
  $("readyDetail").textContent=`assets: ${s.assets_present?"mounted":"missing"}${s.asset_dir?" @ "+s.asset_dir:""}`;
}
render().catch(e=>msg(String(e),"err"));
</script>
</body>
</html>
"##;
