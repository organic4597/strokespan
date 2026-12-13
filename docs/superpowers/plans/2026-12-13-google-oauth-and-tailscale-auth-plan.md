# StrokeSpan Google OAuth 2.0 & Tailscale식 브라우저 계정 연동 계획서 (Phase 2)

작성일: 2026-12-13  
선행 완료: Phase 1 (이메일 회원가입·로그인 `/login`, `/signup`, `/account`, `/admin`, Windows GUI·iPad IPA 회원가입/로그인 분리, `user_roles.provider` 스키마 준비)

## 1. 목표
- Tailscale과 동일하게 **웹 브라우저에서 Google 계정으로 한 번 로그인**하면 Windows·macOS 호스트와 iPad 앱이 자동으로 계정 세션(Refresh Token)을 발급받는 무마찰 인증 흐름 제공.
- 기존 이메일/비밀번호 계정과 동일 이메일의 Google 계정을 안전하게 연동(`google_sub` 검증)하고, `/admin` 콘솔에서 인증 방식(`password` / `google`)을 통합 관리.

## 2. 서버(strokespan-center) 확장 설계
1. **환경 설정 (Graceful Fallback)**:
   - `STROKESPAN_GOOGLE_CLIENT_ID`, `STROKESPAN_GOOGLE_CLIENT_SECRET`, `STROKESPAN_PUBLIC_ORIGIN` 설정 시 Google 로그인 버튼 자동 활성화.
   - Redirect URI: `https://strokespan.pyochang.online/v1/auth/google/callback`
2. **DB 스키마 확장**:
   - `CREATE TABLE IF NOT EXISTS oauth_identities(provider TEXT NOT NULL, subject TEXT NOT NULL, user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE, email TEXT NOT NULL, PRIMARY KEY(provider, subject));`
   - `CREATE TABLE IF NOT EXISTS device_auth_requests(code TEXT PRIMARY KEY, state TEXT UNIQUE NOT NULL, pkce_challenge TEXT NOT NULL, user_id TEXT, expires_at INTEGER NOT NULL);`
3. **Tailscale식 디바이스 브라우저 인증 핸드오프**:
   - **Desktop / iPad 앱**: `POST /v1/auth/browser/start` (PKCE `code_challenge` 전송) → `{ auth_url, poll_id }` 수신 → 시스템 브라우저(`ASWebAuthenticationSession` on iPad / 기본 브라우저 on Windows·macOS)로 `auth_url` 열기.
   - **브라우저**: `/login` 또는 Google OAuth 2.0 완료 → 서버가 `device_auth_requests` 승인.
   - **앱**: `POST /v1/auth/browser/exchange` (`poll_id` + PKCE `code_verifier`)로 1회용 교환 → 기존과 동일한 `{ token, refresh_token }` 발급.

## 3. 보안 요구사항
- OAuth `state` + `nonce` + PKCE(`S256`) 필수 검증.
- Google ID Token의 `email_verified == true` 확인 후에만 기존 이메일 계정 자동 연동 허용.
- `device_auth_requests` 만료 5분, 1회용 소비 후 즉시 삭제.
