# 센터 계정 관리 CLI Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 기존 계정·기기를 보존하면서 안전한 계정 관리 CLI 네 가지를 제공한다.

**Architecture:** 기존 Center 공개 메서드와 CLI 분기를 확장한다. 암호 변경·계정 삭제는 SQLite 트랜잭션으로 묶고, 로그인 삽입 직전에 계정 암호 해시가 아직 같은지 확인한다.

**Tech Stack:** 기존 Rust/Axum/rusqlite/Argon2/clap/serde_json. 새 의존성 없음.

**Spec:** [승인된 CLI 설계](../specs/2026-12-11-center-admin-and-windows-auth-design.md).

## Global Constraints

- 168의 별도 작업트리에서 개발한다. 운영 인스턴스·계정·DB는 변경하지 않는다.
- Windows·센터·새 IPA가 우선이다. 이번에는 센터 CLI만 구현하며 heartbeat·Mac 포팅·IPA 제작·운영 배포는 하지 않는다.
- 비밀번호 UTF-8 8~1024바이트, 비밀정보 출력 금지. 기존 add-user/serve 동작 보존.
- 테스트는 CLI 프로세스와 기존 HTTP router 경계를 사용하며 합성 계정만 쓴다.

## Review Focus

1. 암호 변경 직전 시작된 오래된 비밀번호 로그인(P1 테스트와 동시 요청 회귀).
2. 다른 계정의 로그인·기기 보존(삭제·암호 변경 테스트).
3. 경로 오타가 새 DB·키를 만드는지(존재하지 않는 상태 테스트).
4. 잘못된 암호나 없는 계정 명령의 실패 원자성(검증 실패 회귀).
5. 출력에 비밀번호·토큰·해시가 섞이거나 빈 목록과 오류가 혼동되는지(JSON/출력 검사).

### Task 1: 암호 변경

**Files:** `center/src/lib.rs`, `center/src/main.rs`, `center/tests/flow.rs`.
**Interfaces:** `Center::set_password(&self, email: &str, password: &str) -> Result<()>`; `set-password <account> [--password-stdin]`.

- [x] CLI/API 테스트 `admin_password_change_revokes_logins_but_keeps_devices` 작성.
- [x] `cargo test --offline --locked -p strokespan-center --test flow admin_password_change -- --test-threads=1`이 명령 부재로 실패하는지 확인.
- [x] 공통 암호·계정 검증, 트랜잭션 갱신·세션 삭제, 새 CLI 분기 구현.
- [x] 같은 테스트 통과 확인. 동시 로그인 경합에서 오래된 해시로 세션 삽입을 차단.

### Task 2: 조회·삭제·실패 경로

**Files:** Task 1과 동일.
**Interfaces:** `Center::list_users(&self) -> Result<Vec<String>>`, `Center::list_devices(&self, email: &str) -> Result<Vec<Device>>`, `Center::remove_user(&self, email: &str) -> Result<()>`.

- [x] `admin_listings_are_scoped_and_hide_secrets` 작성·실패 확인 후 JSON 조회 명령 구현.
- [x] `admin_remove_user_is_scoped_and_allows_clean_recreation` 작성·실패 확인 후 트랜잭션 삭제 구현.
- [x] `admin_invalid_password_and_unknown_account_preserve_state`, `admin_commands_require_existing_database_and_key` 추가 회귀 통과. 이 두 검증은 이미 구현한 방어 동작을 확인하므로 별도 RED 증빙으로 세지 않음.
- [x] `admin_password_reset_does_not_leave_concurrent_old_password_sessions`로 경합 후 로그인 상태 검증. 특정 interleaving 강제는 미확인 제한으로 기록.
- [x] 전체 workspace 23 passed / 0 failed, fmt·Clippy exit 0. 독립 검토에서 Critical/Important 없음, Minor 1개 후속 기록.

### Task 3: 기록·인계

**Files:** `README.md`, `docs/ROADMAP.md`, 상위 로드맵 실행 계획, `docs/testing/center-admin-20261211.md`.

- [x] Windows 우선·Mac 후속 검증 정책 반영.
- [x] CLI 사용법·테스트 증빙·미배포 상태 기록.
- [x] P1-01 구현/자동 테스트와 P1-00 설계 진행을 구분. 검증 후 체크포인트는 작업 브랜치에만 만들며 push/배포하지 않는 정책 기록.
