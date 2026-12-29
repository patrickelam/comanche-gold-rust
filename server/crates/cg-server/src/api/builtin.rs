//! Built-in login/asset-setup page served when no web bundle (`web/dist`)
//! is present — e.g. a server built and run without Node. Mirrors the SPA
//! `Gate` view: optional environment-configured admin login, then optional
//! PFF upload. Once authentication/assets are satisfied the page shows a
//! minimal ready/status panel; the full console still requires the built SPA.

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
  <p id="authWarning" class="dim hidden">Admin authentication is disabled because
  <code>CG_SERVER_ADMIN_PASSWORD</code> is unset.</p>
  <div id="assetsView" class="hidden">
    <p>Retail archives not found. Place <code>Cgold.pff</code> and
    <code>Resource.pff</code> from your game install:</p>
    <label class="drop" id="dropCgold">Cgold.pff — drop file or click
      <input type="file" id="fileCgold" class="hidden"></label>
    <label class="drop" id="dropResource">Resource.pff — drop file or click
      <input type="file" id="fileResource" class="hidden"></label>
    <div id="uploadStatus" class="dim"></div>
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
const show = (id) => ["assetsView","loginView","readyView"].forEach(v=>$(v).classList.toggle("hidden", v!==id));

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
  $("authWarning").classList.toggle("hidden", s.auth_required);
  $("logoutBtn").classList.toggle("hidden", !s.auth_required);
  const me=await fetch("/api/auth/me");
  if(!me.ok){ show("loginView"); return; }
  if(!s.assets_present){ show("assetsView"); return; }
  show("readyView");
  finish();
}

$("loginBtn").onclick=async()=>{
  $("loginBtn").disabled=true;
  const r=await fetch("/api/auth/login",{method:"POST",headers:{"Content-Type":"application/json"},body:JSON.stringify({password:$("lpw").value})});
  $("loginBtn").disabled=false;
  if(r.ok){ render(); }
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
