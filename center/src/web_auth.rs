//! Dedicated Web UI pages for Login, Sign Up, Account Portal, and Admin Console.

use axum::{Router, response::Html, routing::get};

pub fn router() -> Router {
    Router::new()
        .route("/login", get(login_page))
        .route("/signup", get(signup_page))
        .route("/account", get(account_page))
        .route("/admin", get(admin_page))
}

const BASE_CSS: &str = r#"
:root {
  --bg: #f7f7f8;
  --surface: #ffffff;
  --inset: #f2f2f5;
  --line: #dcdce0;
  --ink: #111114;
  --muted: #62626b;
  --accent: #1d4ed8;
  --accent-hover: #1e40af;
  --green: #16a34a;
  --danger: #dc2626;
}
@media (prefers-color-scheme: dark) {
  :root {
    --bg: #111113;
    --surface: #18181b;
    --inset: #1f1f23;
    --line: #27272a;
    --ink: #fafafa;
    --muted: #a1a1aa;
    --accent: #3b82f6;
    --accent-hover: #60a5fa;
    --green: #22c55e;
    --danger: #ef4444;
  }
}
* { box-sizing: border-box; }
body {
  margin: 0;
  font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "Malgun Gothic", sans-serif;
  background: var(--bg);
  color: var(--ink);
  line-height: 1.5;
}
a { color: var(--accent); text-decoration: none; }
a:hover { text-decoration: underline; }
.topbar {
  background: var(--surface);
  border-bottom: 1px solid var(--line);
  padding: 14px 24px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
}
.brand { font-weight: 700; font-size: 18px; color: var(--ink); }
.nav { display: flex; gap: 14px; align-items: center; font-size: 14px; }
.nav a { color: var(--muted); font-weight: 500; }
.nav a.active, .nav a:hover { color: var(--ink); text-decoration: none; }
.wrap { max-width: 960px; margin: 36px auto; padding: 0 20px; }
.auth-wrap { max-width: 420px; margin: 56px auto; padding: 0 20px; }
.card {
  background: var(--surface);
  border: 1px solid var(--line);
  border-radius: 12px;
  padding: 24px;
  margin-bottom: 18px;
}
h1 { margin: 0 0 6px; font-size: 22px; }
h2 { margin: 0 0 12px; font-size: 17px; }
.sub { color: var(--muted); font-size: 14px; margin: 0 0 20px; }
label { display: block; font-size: 13px; font-weight: 600; margin-bottom: 6px; }
input[type="text"], input[type="email"], input[type="password"] {
  width: 100%;
  padding: 10px 12px;
  border: 1px solid var(--line);
  border-radius: 8px;
  background: var(--bg);
  color: var(--ink);
  font-size: 14px;
  margin-bottom: 14px;
}
input:focus { outline: 2px solid var(--accent); border-color: var(--accent); background: #fff; }
.btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  padding: 10px 16px;
  border-radius: 8px;
  border: 1px solid var(--line);
  background: var(--surface);
  color: var(--ink);
  font-size: 14px;
  font-weight: 600;
  cursor: pointer;
}
.btn-primary { background: var(--accent); border-color: var(--accent); color: #fff; }
.btn-primary:hover { background: var(--accent-hover); }
.btn-danger { color: var(--danger); border-color: #fecaca; background: #fef2f2; }
.btn-full { width: 100%; }
.btn-sm { padding: 6px 10px; font-size: 12.5px; }
.msg { padding: 10px 12px; border-radius: 8px; font-size: 13.5px; margin-bottom: 14px; display: none; }
.msg.err { display: block; background: #fef2f2; border: 1px solid #fecaca; color: var(--danger); }
.msg.ok { display: block; background: #f0fdf4; border: 1px solid #bbf7d0; color: var(--green); }
.divider { text-align: center; color: var(--muted); font-size: 12.5px; margin: 18px 0; position: relative; }
.divider::before, .divider::after { content: ""; position: absolute; top: 50%; width: 40%; height: 1px; background: var(--line); }
.divider::before { left: 0; }
.divider::after { right: 0; }
.google-box {
  border: 1px dashed var(--line);
  border-radius: 8px;
  padding: 11px 14px;
  text-align: center;
  font-size: 13px;
  color: var(--muted);
  background: var(--inset);
}
.stats { display: grid; grid-template-columns: repeat(auto-fit, minmax(180px, 1fr)); gap: 12px; margin-bottom: 18px; }
.stat { background: var(--surface); border: 1px solid var(--line); border-radius: 10px; padding: 16px; }
.stat .k { font-size: 12.5px; color: var(--muted); }
.stat .v { font-size: 26px; font-weight: 700; margin-top: 4px; }
table { width: 100%; border-collapse: collapse; font-size: 13.5px; }
th, td { text-align: left; padding: 10px 8px; border-bottom: 1px solid var(--line); }
th { font-size: 12px; color: var(--muted); font-weight: 600; }
.badge { display: inline-block; padding: 2px 8px; border-radius: 999px; font-size: 12px; font-weight: 600; }
.badge-on { background: #dcfce7; color: #166534; }
.badge-off { background: var(--inset); color: var(--muted); }
.badge-admin { background: #dbeafe; color: #1e40af; }
.foot-link { text-align: center; font-size: 13.5px; color: var(--muted); margin-top: 16px; }
"#;

fn shell(title: &str, active: &str, body: &str) -> Html<String> {
    let nav_cls = |k: &str| if active == k { "active" } else { "" };
    Html(format!(
        r#"<!doctype html>
<html lang="ko">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title} — StrokeSpan</title>
<style>{BASE_CSS}</style>
</head>
<body>
<header class="topbar">
  <a class="brand" href="/" style="display:inline-flex;align-items:center;gap:10px"><img src="/assets/icon.png" alt="StrokeSpan" width="26" height="26" style="border-radius:6px"><span>StrokeSpan</span></a>
  <nav class="nav">
    <a href="/" class="{home}">다운로드</a>
    <a href="/account" class="{acc}">내 계정</a>
    <a href="/admin" id="nav-admin" class="{adm}" style="display:none">관리자</a>
    <a href="/login" id="nav-login" class="{log}">로그인</a>
    <a href="/signup" id="nav-signup" class="{sig}">회원가입</a>
  </nav>
</header>
{body}
<script>
(async () => {{
  const token = localStorage.getItem('strokespan_token');
  if (!token) return;
  try {{
    const res = await fetch('/v1/auth/me', {{ headers: {{ Authorization: 'Bearer ' + token }} }});
    if (!res.ok) return;
    const me = await res.json();
    document.getElementById('nav-login').style.display = 'none';
    document.getElementById('nav-signup').style.display = 'none';
    if (me.is_admin) document.getElementById('nav-admin').style.display = '';
  }} catch (_) {{}}
}})();
</script>
</body>
</html>"#,
        home = nav_cls("home"),
        acc = nav_cls("account"),
        adm = nav_cls("admin"),
        log = nav_cls("login"),
        sig = nav_cls("signup"),
    ))
}

async fn login_page() -> Html<String> {
    shell(
        "로그인",
        "login",
        r#"<main class="auth-wrap">
  <div class="card">
    <h1>StrokeSpan 로그인</h1>
    <p class="sub">Windows · macOS · iPad 기기를 하나의 계정으로 연결합니다.</p>
    <div id="msg" class="msg"></div>
    <form id="login-form">
      <label for="email">이메일 또는 계정 ID</label>
      <input id="email" type="text" autocomplete="username" required placeholder="you@example.com">
      <label for="password">비밀번호</label>
      <input id="password" type="password" autocomplete="current-password" required placeholder="8자 이상">
      <button class="btn btn-primary btn-full" type="submit">로그인</button>
    </form>
    <div class="divider">또는</div>
    <div id="google-slot" class="google-box">Google 계정 로그인 확인 중...</div>
    <div class="foot-link">계정이 없으신가요? <a id="alt-auth-link" href="/signup">회원가입</a></div>
  </div>
</main>
<script>
const params = new URLSearchParams(window.location.search);
const deviceCode = params.get('device_code') || '';
if (deviceCode) {
  document.getElementById('alt-auth-link').href = '/signup?device_code=' + encodeURIComponent(deviceCode);
}
(async () => {
  const slot = document.getElementById('google-slot');
  try {
    const res = await fetch('/v1/auth/providers');
    const data = res.ok ? await res.json() : { google_enabled: false };
    if (data.google_enabled) {
      const href = '/v1/auth/google/start' + (deviceCode ? ('?device_code=' + encodeURIComponent(deviceCode)) : '');
      slot.outerHTML = '<a class="btn btn-ghost btn-full" href="' + href + '">Google 계정으로 계속하기</a>';
    } else {
      slot.textContent = 'Google 로그인은 서버에 OAuth 클라이언트 설정 후 자동 활성화됩니다.';
    }
  } catch (_) {
    slot.textContent = 'Google 로그인 상태를 확인할 수 없습니다.';
  }
})();
document.getElementById('login-form').addEventListener('submit', async (e) => {
  e.preventDefault();
  const msg = document.getElementById('msg');
  msg.className = 'msg';
  const email = document.getElementById('email').value.trim();
  const password = document.getElementById('password').value;
  try {
    const res = await fetch('/v1/auth/login', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ email, password })
    });
    if (!res.ok) {
      msg.textContent = res.status === 429 ? '요청이 너무 많습니다. 잠시 후 다시 시도하세요.' : '이메일 또는 비밀번호가 올바르지 않습니다.';
      msg.className = 'msg err';
      return;
    }
    const data = await res.json();
    localStorage.setItem('strokespan_token', data.token);
    if (data.refresh_token) localStorage.setItem('strokespan_refresh', data.refresh_token);
    if (deviceCode) {
      const ap = await fetch('/v1/auth/browser/approve', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', Authorization: 'Bearer ' + data.token },
        body: JSON.stringify({ device_code: deviceCode })
      });
      if (ap.ok) {
        msg.textContent = '앱 인증이 완료되었습니다! 이제 StrokeSpan 앱으로 돌아가세요.';
        msg.className = 'msg ok';
        return;
      }
    }
    window.location.href = '/account';
  } catch (err) {
    msg.textContent = '서버 연결에 실패했습니다.';
    msg.className = 'msg err';
  }
});
</script>"#,
    )
}

async fn signup_page() -> Html<String> {
    shell(
        "회원가입",
        "signup",
        r#"<main class="auth-wrap">
  <div class="card">
    <h1>StrokeSpan 회원가입</h1>
    <p class="sub">가입 후 Windows·macOS 호스트와 iPad 앱에서 바로 로그인할 수 있습니다.</p>
    <div id="msg" class="msg"></div>
    <form id="signup-form">
      <label for="email">이메일 또는 계정 ID</label>
      <input id="email" type="text" autocomplete="username" required placeholder="you@example.com">
      <label for="password">비밀번호 (8자 이상)</label>
      <input id="password" type="password" autocomplete="new-password" minlength="8" required placeholder="최소 8자 이상">
      <label for="confirm">비밀번호 확인</label>
      <input id="confirm" type="password" autocomplete="new-password" minlength="8" required placeholder="비밀번호를 다시 입력">
      <button class="btn btn-primary btn-full" type="submit">계정 만들기</button>
    </form>
    <div class="divider">또는</div>
    <div id="google-slot" class="google-box">Google 계정 로그인 확인 중...</div>
    <div class="foot-link">이미 계정이 있으신가요? <a id="alt-auth-link" href="/login">로그인</a></div>
  </div>
</main>
<script>
const params = new URLSearchParams(window.location.search);
const deviceCode = params.get('device_code') || '';
if (deviceCode) {
  document.getElementById('alt-auth-link').href = '/login?device_code=' + encodeURIComponent(deviceCode);
}
(async () => {
  const slot = document.getElementById('google-slot');
  try {
    const res = await fetch('/v1/auth/providers');
    const data = res.ok ? await res.json() : { google_enabled: false };
    if (data.google_enabled) {
      const href = '/v1/auth/google/start' + (deviceCode ? ('?device_code=' + encodeURIComponent(deviceCode)) : '');
      slot.outerHTML = '<a class="btn btn-ghost btn-full" href="' + href + '">Google 계정으로 시작하기</a>';
    } else {
      slot.textContent = 'Google 로그인은 서버에 OAuth 클라이언트 설정 후 자동 활성화됩니다.';
    }
  } catch (_) {
    slot.textContent = 'Google 로그인 상태를 확인할 수 없습니다.';
  }
})();
document.getElementById('signup-form').addEventListener('submit', async (e) => {
  e.preventDefault();
  const msg = document.getElementById('msg');
  msg.className = 'msg';
  const email = document.getElementById('email').value.trim();
  const password = document.getElementById('password').value;
  const confirm = document.getElementById('confirm').value;
  if (password.length < 8) {
    msg.textContent = '비밀번호는 최소 8자 이상이어야 합니다.';
    msg.className = 'msg err';
    return;
  }
  if (password !== confirm) {
    msg.textContent = '비밀번호가 일치하지 않습니다.';
    msg.className = 'msg err';
    return;
  }
  try {
    const res = await fetch('/v1/auth/signup', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ email, password })
    });
    if (!res.ok) {
      if (res.status === 409) msg.textContent = '이미 사용 중인 계정입니다.';
      else if (res.status === 429) msg.textContent = '가입 요청이 너무 많습니다. 1분 후 다시 시도하세요.';
      else msg.textContent = '입력 값을 확인하세요 (비밀번호 8자 이상).';
      msg.className = 'msg err';
      return;
    }
    const data = await res.json();
    localStorage.setItem('strokespan_token', data.token);
    if (data.refresh_token) localStorage.setItem('strokespan_refresh', data.refresh_token);
    if (deviceCode) {
      const ap = await fetch('/v1/auth/browser/approve', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', Authorization: 'Bearer ' + data.token },
        body: JSON.stringify({ device_code: deviceCode })
      });
      if (ap.ok) {
        msg.textContent = '가입 및 앱 인증이 완료되었습니다! 이제 StrokeSpan 앱으로 돌아가세요.';
        msg.className = 'msg ok';
        return;
      }
    }
    window.location.href = '/account';
  } catch (err) {
    msg.textContent = '서버 연결에 실패했습니다.';
    msg.className = 'msg err';
  }
});
</script>"#,
    )
}

async fn account_page() -> Html<String> {
    shell(
        "내 계정",
        "account",
        r#"<main class="wrap">
  <div class="card" style="display:flex;justify-content:space-between;align-items:center;flex-wrap:wrap;gap:12px">
    <div>
      <h1 id="acc-email">내 계정</h1>
      <p class="sub" id="acc-role" style="margin:0">계정 정보를 불러오는 중…</p>
    </div>
    <div style="display:flex;gap:8px">
      <a href="/admin" id="btn-admin" class="btn" style="display:none">관리자 콘솔</a>
      <button id="btn-logout" class="btn">로그아웃</button>
    </div>
  </div>

  <div class="card">
    <h2>등록된 PC 기기</h2>
    <div id="dev-msg" class="msg"></div>
    <table>
      <thead><tr><th>PC 이름</th><th>상태</th><th>엔드포인트</th><th>동작</th></tr></thead>
      <tbody id="dev-rows"><tr><td colspan="4" style="color:var(--muted)">불러오는 중…</td></tr></tbody>
    </table>
  </div>

  <div class="card" style="max-width:460px">
    <h2>비밀번호 변경</h2>
    <div id="pw-msg" class="msg"></div>
    <form id="pw-form">
      <label for="cur-pw">현재 비밀번호</label>
      <input id="cur-pw" type="password" required>
      <label for="new-pw">새 비밀번호 (8자 이상)</label>
      <input id="new-pw" type="password" minlength="8" required>
      <button class="btn btn-primary" type="submit">비밀번호 변경</button>
    </form>
  </div>
</main>
<script>
const token = localStorage.getItem('strokespan_token');
if (!token) window.location.href = '/login';
const authHeaders = { Authorization: 'Bearer ' + token, 'Content-Type': 'application/json' };

async function loadAccount() {
  const meRes = await fetch('/v1/auth/me', { headers: authHeaders });
  if (!meRes.ok) {
    localStorage.removeItem('strokespan_token');
    window.location.href = '/login';
    return;
  }
  const me = await meRes.json();
  document.getElementById('acc-email').textContent = me.email;
  document.getElementById('acc-role').textContent = (me.is_admin ? '관리자 계정 · ' : '일반 계정 · ') + '인증 방식: ' + me.provider;
  if (me.is_admin) document.getElementById('btn-admin').style.display = '';

  const devRes = await fetch('/v1/devices', { headers: authHeaders });
  const tbody = document.getElementById('dev-rows');
  if (!devRes.ok) { tbody.innerHTML = '<tr><td colspan="4">기기 목록을 불러오지 못했습니다.</td></tr>'; return; }
  const data = await devRes.json();
  const list = data.devices || [];
  if (!list.length) {
    tbody.innerHTML = '<tr><td colspan="4" style="color:var(--muted)">등록된 PC가 없습니다. Windows/macOS 앱에서 로그인해 등록하세요.</td></tr>';
    return;
  }
  tbody.innerHTML = '';
  for (const d of list) {
    const tr = document.createElement('tr');
    tr.innerHTML = `<td><strong>${escapeHtml(d.name)}</strong></td>
      <td><span class="badge ${d.online ? 'badge-on' : 'badge-off'}">${d.online ? '온라인' : '오프라인'}</span></td>
      <td style="font-family:monospace;font-size:12.5px">${escapeHtml((d.endpoints || [d.endpoint]).filter(Boolean).join(', '))}</td>
      <td><button class="btn btn-danger btn-sm" data-id="${escapeHtml(d.id)}">삭제</button></td>`;
    tr.querySelector('button').addEventListener('click', async () => {
      if (!confirm('이 PC 등록을 삭제할까요?')) return;
      await fetch('/v1/devices/' + encodeURIComponent(d.id), { method: 'DELETE', headers: authHeaders });
      loadAccount();
    });
    tbody.appendChild(tr);
  }
}
function escapeHtml(s) { return String(s || '').replace(/[&<>"']/g, c => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c])); }

document.getElementById('btn-logout').addEventListener('click', async () => {
  const refresh = localStorage.getItem('strokespan_refresh');
  await fetch('/v1/auth/logout', { method: 'POST', headers: authHeaders, body: JSON.stringify(refresh ? { refresh_token: refresh } : {}) }).catch(() => {});
  localStorage.removeItem('strokespan_token');
  localStorage.removeItem('strokespan_refresh');
  window.location.href = '/login';
});

document.getElementById('pw-form').addEventListener('submit', async (e) => {
  e.preventDefault();
  const msg = document.getElementById('pw-msg');
  msg.className = 'msg';
  const res = await fetch('/v1/auth/password', {
    method: 'POST',
    headers: authHeaders,
    body: JSON.stringify({
      current_password: document.getElementById('cur-pw').value,
      new_password: document.getElementById('new-pw').value
    })
  });
  if (res.ok) {
    msg.textContent = '비밀번호가 변경되었습니다. 다시 로그인해 주세요.';
    msg.className = 'msg ok';
    localStorage.removeItem('strokespan_token');
    localStorage.removeItem('strokespan_refresh');
    setTimeout(() => window.location.href = '/login', 1200);
  } else {
    msg.textContent = res.status === 401 ? '현재 비밀번호가 일치하지 않습니다.' : '새 비밀번호는 8자 이상이어야 합니다.';
    msg.className = 'msg err';
  }
});

loadAccount();
</script>"#,
    )
}

async fn admin_page() -> Html<String> {
    shell(
        "관리자 콘솔",
        "admin",
        r#"<main class="wrap">
  <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:16px">
    <div>
      <h1>StrokeSpan 관리자 콘솔</h1>
      <p class="sub" style="margin:0">전체 계정·권한·등록 기기를 통합 관리합니다.</p>
    </div>
    <button id="btn-refresh" class="btn">새로고침</button>
  </div>
  <div id="adm-msg" class="msg"></div>

  <div class="stats">
    <div class="stat"><div class="k">전체 계정</div><div class="v" id="st-users">-</div></div>
    <div class="stat"><div class="k">등록된 PC</div><div class="v" id="st-devs">-</div></div>
    <div class="stat"><div class="k">현재 온라인 PC</div><div class="v" id="st-online">-</div></div>
  </div>

  <div class="card">
    <h2>사용자 계정 관리</h2>
    <table>
      <thead><tr><th>계정</th><th>권한</th><th>인증 방식</th><th>등록 PC</th><th>동작</th></tr></thead>
      <tbody id="adm-users"><tr><td colspan="5" style="color:var(--muted)">불러오는 중…</td></tr></tbody>
    </table>
  </div>

  <div class="card" id="log-card">
    <h2 id="log-title">계정별 오류 · 통신 장애 로그</h2>
    <p class="sub" style="margin-bottom:12px">최근 3일 이내 기록만 유지합니다. 비밀번호와 토큰은 기록하지 않습니다.</p>
    <table>
      <thead><tr><th>시각</th><th>계정</th><th>분류</th><th>요청</th><th>상태</th><th>내용</th></tr></thead>
      <tbody id="adm-logs"><tr><td colspan="6" style="color:var(--muted)">계정의 ‘로그’ 버튼을 선택하세요.</td></tr></tbody>
    </table>
  </div>

  <div class="card">
    <h2>전체 등록 기기 현황</h2>
    <table>
      <thead><tr><th>소유자</th><th>PC 이름</th><th>상태</th><th>엔드포인트</th><th>동작</th></tr></thead>
      <tbody id="adm-devs"><tr><td colspan="5" style="color:var(--muted)">불러오는 중…</td></tr></tbody>
    </table>
  </div>
</main>
<script>
const token = localStorage.getItem('strokespan_token');
if (!token) window.location.href = '/login';
const authHeaders = { Authorization: 'Bearer ' + token, 'Content-Type': 'application/json' };
function escapeHtml(s) { return String(s || '').replace(/[&<>"']/g, c => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c])); }

async function loadAdmin() {
  const msg = document.getElementById('adm-msg');
  msg.className = 'msg';
  const res = await fetch('/v1/admin/overview', { headers: authHeaders });
  if (res.status === 401) { window.location.href = '/login'; return; }
  if (res.status === 403) {
    msg.textContent = '관리자 권한이 없는 계정입니다.';
    msg.className = 'msg err';
    return;
  }
  if (!res.ok) { msg.textContent = '관리자 정보를 불러오지 못했습니다.'; msg.className = 'msg err'; return; }
  const data = await res.json();
  document.getElementById('st-users').textContent = data.total_users;
  document.getElementById('st-devs').textContent = data.total_devices;
  document.getElementById('st-online').textContent = data.online_devices;

  const ut = document.getElementById('adm-users');
  ut.innerHTML = '';
  for (const u of data.users) {
    const tr = document.createElement('tr');
    tr.innerHTML = `<td><strong>${escapeHtml(u.email)}</strong></td>
      <td>${u.is_admin ? '<span class="badge badge-admin">관리자</span>' : '<span class="badge badge-off">일반</span>'}</td>
      <td>${escapeHtml(u.provider)}</td>
      <td>${u.device_count}</td>
      <td style="display:flex;gap:6px">
        <button class="btn btn-sm toggle-role">${u.is_admin ? '권한 해제' : '관리자 지정'}</button>
        <button class="btn btn-sm user-logs">로그</button>
        <button class="btn btn-danger btn-sm del-user">삭제</button>
      </td>`;
    tr.querySelector('.toggle-role').addEventListener('click', async () => {
      const r = await fetch('/v1/admin/users/' + encodeURIComponent(u.id) + '/role', {
        method: 'POST', headers: authHeaders, body: JSON.stringify({ is_admin: !u.is_admin })
      });
      if (!r.ok) { msg.textContent = '본인 관리자 권한은 해제할 수 없습니다.'; msg.className = 'msg err'; }
      else loadAdmin();
    });
    tr.querySelector('.user-logs').addEventListener('click', () => loadLogs(u));
    tr.querySelector('.del-user').addEventListener('click', async () => {
      if (!confirm(u.email + ' 계정을 삭제할까요? 연결된 PC와 세션도 모두 제거됩니다.')) return;
      const r = await fetch('/v1/admin/users/' + encodeURIComponent(u.id), { method: 'DELETE', headers: authHeaders });
      if (!r.ok) { msg.textContent = '본인 계정은 삭제할 수 없습니다.'; msg.className = 'msg err'; }
      else loadAdmin();
    });
    ut.appendChild(tr);
  }

  const dt = document.getElementById('adm-devs');
  dt.innerHTML = '';
  if (!data.devices.length) {
    dt.innerHTML = '<tr><td colspan="5" style="color:var(--muted)">등록된 PC가 없습니다.</td></tr>';
  }
  for (const d of data.devices) {
    const tr = document.createElement('tr');
    tr.innerHTML = `<td>${escapeHtml(d.owner_email)}</td>
      <td><strong>${escapeHtml(d.name)}</strong></td>
      <td><span class="badge ${d.online ? 'badge-on' : 'badge-off'}">${d.online ? '온라인' : '오프라인'}</span></td>
      <td style="font-family:monospace;font-size:12px">${escapeHtml((d.endpoints || []).join(', '))}</td>
      <td><button class="btn btn-danger btn-sm">강제 해제</button></td>`;
    tr.querySelector('button').addEventListener('click', async () => {
      if (!confirm(d.name + ' 기기를 강제 해제할까요?')) return;
      await fetch('/v1/admin/devices/' + encodeURIComponent(d.id), { method: 'DELETE', headers: authHeaders });
      loadAdmin();
    });
    dt.appendChild(tr);
  }
}

const logLabels = { auth_error: '인증 오류', request_error: '요청 오류', rate_limited: '요청 제한', server_error: '서버 오류', slow_request: '지연 응답' };
async function loadLogs(user) {
  const msg = document.getElementById('adm-msg');
  document.getElementById('log-title').textContent = user.email + ' · 최근 오류 로그';
  const body = document.getElementById('adm-logs');
  body.innerHTML = '<tr><td colspan="6" style="color:var(--muted)">불러오는 중…</td></tr>';
  let res;
  try {
    res = await fetch('/v1/admin/logs?account=' + encodeURIComponent(user.id), { headers: authHeaders });
  } catch (_) {
    res = null;
  }
  if (!res || !res.ok) {
    msg.textContent = '계정 로그를 불러오지 못했습니다.';
    msg.className = 'msg err';
    body.innerHTML = '<tr><td colspan="6" style="color:var(--muted)">기록을 표시할 수 없습니다.</td></tr>';
    return;
  }
  let logs;
  try { logs = await res.json(); } catch (_) { logs = []; }
  if (!logs.length) {
    body.innerHTML = '<tr><td colspan="6" style="color:var(--muted)">최근 3일간 기록된 오류가 없습니다.</td></tr>';
    return;
  }
  body.innerHTML = '';
  for (const log of logs) {
    const tr = document.createElement('tr');
    const time = new Date(log.at * 1000).toLocaleString('ko-KR');
    tr.innerHTML = `<td>${escapeHtml(time)}</td><td>${escapeHtml(log.account)}</td>
      <td>${escapeHtml(logLabels[log.kind] || log.kind)}</td>
      <td style="font-family:monospace;font-size:12px">${escapeHtml(log.route)}</td>
      <td>${escapeHtml(log.status)}</td><td>${escapeHtml(log.detail)}</td>`;
    body.appendChild(tr);
  }
}

document.getElementById('btn-refresh').addEventListener('click', loadAdmin);
loadAdmin();
</script>"#,
    )
}
