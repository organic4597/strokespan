# 센터 계정 관리 CLI 검증 기록

날짜: 2026-12-11. 기준 커밋: `f29b57f100e3f5895c32a49d91b9cbc5a3832924`.
개발 위치: 168 `/home1/strokespan-center-admin-20261211`, 브랜치 `work/center-admin-20261211`.
소스: 이 기록과 같은 변경에 포함된 `center/src/lib.rs`, `center/src/main.rs`, `center/tests/flow.rs`.

## 승인·범위

- 계정 관리 CLI 정책 및 실제 CLI + 기존 HTTP router 테스트 경계는 사용자 승인.
- Windows 호스트·인증센터·새 IPA 우선. 이번 구현은 센터 관리 CLI까지이며 Mac 포팅·heartbeat·영속 신원·refresh·IPA 제작은 미구현.
- 기존 main의 문서 작업은 원래 작업트리에 보존. 운영 계정·운영 DB·101 서비스 변경 없음.

## 실행 환경

- Rocky Linux 9.7 개발 서버 168, 기존 설치된 stable Rust와 로컬 Cargo 캐시 사용. 의존성 추가·다운로드 없음.
- bwrap `--unshare-all`, 외부 네트워크 없음, 테스트용 독립 loopback만 사용.
- 소스·도구·Cargo registry는 읽기 전용. host HOME·자격증명·운영 소켓·다른 서비스 경로는 노출하지 않음.
- 빈 환경에서 PATH/HOME/TMPDIR/Cargo 경로·오프라인 모드·jobs·debug 설정·LANG만 지정.
- 쓰기 영역은 테스트 전용 scratch. 2 GiB tmpfs, inode 150000, 주소 공간 4 GiB, CPU 한 코어, CPU 시간 180초/프로세스, 프로세스 제한 128, 파일 제한 128 MiB/파일, FD 1024, 벽시계 300초/명령.
- 최종 fmt·Clippy·workspace 검증은 추가로 임시 cgroup scope의 TasksMax=128, MemoryMax=5G, CPUQuota=100% 안에서 재실행했다. 영구 서비스·타이머는 추가하지 않았다.
- 실행 래퍼와 원본 로그는 168 `/home1/strokespan-center-admin-checks-20261211/`에 보관. 임시 빌드·가상 계정 데이터는 검증 후 tmpfs 해제로 제거.

## 명령·결과

아래 cargo 명령은 위 래퍼 안에서 실행했다.

| 단계 | 명령 | 결과 |
| --- | --- | --- |
| 기준선 | `cargo test --offline --locked --workspace -- --test-threads=1` | 17 passed, 0 failed |
| RED | `cargo test --offline --locked -p strokespan-center --test flow admin_password_change -- --test-threads=1` | `set-password` 명령 부재로 실패 확인 |
| GREEN | 같은 명령 | 통과 |
| RED | `cargo test --offline --locked -p strokespan-center --test flow admin_listings -- --test-threads=1` | `list-users` 명령 부재로 실패 확인 |
| GREEN | 같은 명령 | 통과 |
| RED | `cargo test --offline --locked -p strokespan-center --test flow admin_remove -- --test-threads=1` | `remove-user` 명령 부재로 실패 확인 |
| GREEN | 같은 명령 | 통과 |
| T1/T2 회귀 | `cargo test --offline --locked --workspace -- --test-threads=1` | 23 passed, 0 failed. 센터 흐름 10개 중 6개 신규 |
| 형식 | `cargo fmt --all -- --check` | exit 0 |
| 정적 검사 | `cargo clippy --offline --locked --workspace --all-targets -- -D warnings` | exit 0. Linux manifest의 기존 플랫폼 의존성 경고 4개는 아래 구분 |

Clippy 출력에는 Linux에서 사용하지 않는 호스트 의존성 `clap`, `jpeg-encoder`, `reqwest`, `rpassword`에 대한 manifest 경고가 있다. 해당 호스트 의존성은 Windows에서 사용하므로 이번 변경에서 삭제하지 않았다. “경고 없음”으로 보고하지 않는다.

## 신규 테스트가 확인한 동작

| 테스트 | 관찰 결과 |
| --- | --- |
| `admin_password_change_revokes_logins_but_keeps_devices` | 새 암호 로그인, 이전 암호·토큰 거부, PC ID·등록 보존, 다른 계정 세션 유지 |
| `admin_listings_are_scoped_and_hide_secrets` | 정렬된 JSON 계정 목록, 계정별 기기 목록·빈 배열·없는 계정 오류, 비밀정보 미출력 |
| `admin_remove_user_is_scoped_and_allows_clean_recreation` | 삭제 계정 로그인 거부, 다른 계정 기기 유지, 재생성한 같은 이름 계정은 빈 등록 목록, 옛 토큰 거부 |
| `admin_invalid_password_and_unknown_account_preserve_state` | 빈 값·7바이트·1025바이트·UTF-8 6바이트 암호 거부, 기존 세션/암호 보존, UTF-8 8바이트 암호 허용 |
| `admin_commands_require_existing_database_and_key` | 관리 명령 네 가지 모두 DB/키 누락 오류, 잘못된 경로에 새 파일 생성 없음 |
| `admin_password_reset_does_not_leave_concurrent_old_password_sessions` | 동시 로그인·암호 변경 완료 후 옛 암호 세션이 유효하게 남지 않음 |

## 독립 검토

별도 읽기 전용 리뷰에서 Critical/Important 지적 없음. Minor 1개:

- 동시 로그인 테스트는 “옛 해시 읽기 → 암호 변경 → 세션 삽입”의 정확한 순서를 강제하지 않는다. 따라서 해당 회귀 테스트만으로 모든 interleaving을 증명하지 않는다. 삽입 시 현재 사용자 해시를 재확인하는 SQL은 구현·검토했으며, 결정적 경합 재현 수단은 후속 테스트 개선으로 남겼다.

## 미확인·미배포

- 새 변경의 Windows CI·Windows 호스트 실기기·DPAPI·iPad 설치·Mac 검증은 실행하지 않았다. Linux 자동 테스트와 구분한다.
- 새 API·DB 스키마·heartbeat·영속 인증서·기기 토큰·refresh를 추가하지 않았다. heartbeat 제안값은 30초 보고/90초 미수신 표시이며 아직 확정·실측값이 아니다.
- 새 IPA·정식 릴리스·GitHub push·main 병합·101 적용은 수행하지 않았다.
- 이미 발급된 티켓·열린 직접 세션은 비밀번호 변경/계정 삭제로 즉시 종료되지 않는다. 이 변경은 계정 로그인과 신규 승인 경로를 차단한다.
