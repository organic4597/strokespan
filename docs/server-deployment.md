# StrokeSpan 운영 서버 구축 계획

## 현재 운영 적용 시 주의 (2026-12-11)

이 문서의 아래 본문은 초기 구축 설계와 예시를 보존한 것입니다. **현재 101 운영 절차로 그대로 실행하지 마세요.** 본문에 남은 8080/Caddy·직접 빌드·A 레코드·백업 보관 기간 예시는 현재 호스트 규약을 대체하지 않습니다.

- 개발·시험: `192.168.1.168:/home1/strokespan-develop`. 운영: `192.168.1.101`.
- 공개 주소: `https://strokespan.pyochang.online`. Cloudflare 원격 관리 Tunnel → nginx `127.0.0.1:45901` → center `127.0.0.1:45900`. 별도 80/443 인바운드 개방·Caddy 설치·Tunnel 재시작을 요구하지 않습니다.
- 현재 다운로드 화면은 `/`, `/releases`, 상태 확인은 `/healthz`입니다. 인증 API만 있던 초기 버전과 구분합니다.
- 배포는 검증된 정식 GitHub Release의 출처·CI·해시를 확인하고 재빌드 없이 적용합니다. 운영 소스 직접 수정·서버 직접 빌드는 하지 않습니다.
- 다운로드 카탈로그는 101의 `strokespan-release-sync.timer`가 10분마다 최신 게시 릴리스를 확인해 `SHA256SUMS.txt` 검증 후 `/home1/strokespan/data/releases`를 교체합니다. 페이지 요약은 GitHub 릴리스 제목을 사용하며, 센터 바이너리는 자동 교체하지 않습니다. 배포 기록은 `docs/deployments/`에 남깁니다.
- DB·서명 키·계정·세션·설정을 보존합니다. 백업은 `/srv/nas/wd-1tb/service-backups/strokespan-center/latest`의 최신 정상 복구 세트 정책을 따릅니다. 쓰기 전 실제 마운트·여유 공간을 확인합니다.
- 아래의 운영 DB SQL·복원·키 교체 예시는 현재 상태에 적용을 승인한 명령이 아닙니다. 후속 스키마 도입 전 [구현·검증 계획](superpowers/plans/2026-12-11-roadmap-execution.md)의 T5 이행·복구 검증과 호스트 규약을 우선합니다.

---

상태: 운영 반영 준비안 · 최종 수정 2026-12-10
대상: 운영/개발 서버 1대에 `strokespan-center`(로그인 센터)를 올리고, 도메인·TLS·백업·모니터링까지 갖추는 작업

## 1. 목적과 범위

이 문서는 StrokeSpan 계정 로그인 센터를 운영 서버에 구축하기 위한 결정 사항, 단계별 절차, 설정 파일, 검증 기준, 운영 절차를 한곳에 모은다. 서버가 하는 일은 **계정 인증, 기기 등록, 6자리 코드 승인, 일회용 연결 티켓 발급**뿐이다. 화면과 펜 데이터는 iPad와 데스크톱 호스트 사이를 직접 오가며 서버를 지나지 않는다.

범위에 포함:

- Linux 서버에 `strokespan-center` 바이너리 배치
- 도메인, 역방향 프록시 TLS, 방화벽
- SQLite 데이터베이스와 서명 키 관리
- systemd 서비스, 백업, 모니터링, 업데이트·롤백
- 호스트·iPad를 실제로 연결해 검증하는 절차

범위에서 제외:

- 외부 네트워크용 미디어 릴레이 (아직 구현되지 않음)
- 가상 모니터/화면 확장
- 공개 회원가입, 비밀번호 찾기 메일, OAuth
- 다중 서버·PostgreSQL 전환 (현재 구조는 단일 인스턴스 전제)

## 2. 결론 요약

| 항목 | 결정 |
| --- | --- |
| 서버 프로세스 | `strokespan-center serve --listen 127.0.0.1:8080` 단일 인스턴스 |
| 외부 노출 | 역방향 프록시에서 HTTPS 종료. **8080은 절대 외부에 열지 않음** |
| 역방향 프록시 | Caddy 권장(인증서 자동 갱신). 이미 nginx를 쓰면 nginx 대안 사용 |
| 저장소 | SQLite WAL, 서버 로컬 디스크. 네트워크 파일시스템 금지 |
| 계정 생성 | 운영자 CLI로만 생성. 공개 가입 경로 없음 |
| 비밀번호 | Argon2id(라이브러리 기본 파라미터) |
| 서명 키 | Ed25519 PKCS#8 파일, 서버 밖 오프라인 백업 |
| 백업 | 매일 SQLite `.backup` + 오프사이트 사본, 월 1회 복구 훈련 |
| 시간 동기화 | 필수. 티켓이 90초 창으로 검증되므로 NTP 오차 주의 |
| 인스턴스 수 | 1대. 수평 확장·다중 복제본 금지 |
| 미디어 경로 | 서버 비경유. 검증 기준은 7장 참고 |

## 3. 아키텍처

```text
                        ┌──────────────────────────────┐
                        │  운영 서버 (Linux, 1대)       │
   iPad ──HTTPS 443────▶│  Caddy ──▶ 127.0.0.1:8080    │
     │                  │           strokespan-center  │
     │                  │           SQLite + Ed25519   │
     │                  └──────────────────────────────┘
     │
     └──WSS 직접 연결 (LAN/핫스팟/USB)──▶ 데스크톱 호스트 (Windows/macOS)
                                         화면 JPEG ↓ · 펜 JSON ↑
```

신뢰 경계:

- **서버는 인증 기관**이다. 계정 비밀번호, 기기 등록 정보, 티켓 서명 키를 가진다.
- **호스트는 검증자**다. 서버 공개키로 티켓 서명을 로컬에서 확인하고, 티켓에 묶인 호스트 id와 TLS 지문이 자신과 일치할 때만 세션을 연다.
- **iPad는 요청자**다. 로그인 토큰으로 센터에서 티켓을 받아 호스트에 직접 접속한다.
- 서버가 침해되면 새 티켓을 위조할 수 있다. 다만 티켓은 대상 호스트와 TLS 지문에 묶이므로 다른 PC로 옮겨 쓸 수는 없다.

데이터 흐름:

1. 호스트가 시작하며 TLS 인증서를 새로 만들고, 센터에 기기 이름·LAN 주소·지문을 등록한다. 센터는 6자리 코드(5분)와 자신의 공개키를 돌려준다.
2. iPad가 같은 계정으로 로그인하고 코드를 승인하면, 센터는 해당 호스트용 티켓(연결 90초, 세션 1시간, 1회용)을 발급한다.
3. iPad는 `wss://<호스트 LAN IP>:45902/session`에 티켓을 들고 직접 접속한다. 호스트가 서명·지문·만료를 확인하고 스트리밍을 시작한다.
4. 이후 화면·펜 데이터는 서버를 거치지 않는다. 서버 장애가 이미 열린 직접 세션을 끊지 않는다(세션 만료 전까지).

## 4. 구축 전에 확정할 사항

아래 값이 정해져야 3~5장을 실제 명령으로 바꿀 수 있다. 모르는 항목은 그대로 두고 스테이징에서 먼저 검증한다.

| 항목 | 예시 | 정하는 사람/근거 |
| --- | --- | --- |
| 센터 도메인 | `center.example.com` | 운영 도메인 정책 |
| 서버 OS | Ubuntu 24.04 LTS | 서버 담당 |
| 서버 사양 | 1 vCPU / 1 GB RAM / 20 GB SSD | 계정 수백 명 규모면 충분 |
| 공인 IP·DNS 관리 | A 레코드 1개 | 도메인 관리자 |
| 80/443 인바운드 | 허용 | 방화벽/클라우드 보안그룹 |
| 프록시 | Caddy 신규 또는 기존 nginx | 서버 담당 |
| SSH 접속 | 키 기반, 22번 제한 | 서버 담당 |
| 백업 보관소 | 오브젝트 스토리지 또는 별도 서버 | 운영 정책 |
| 관리자 계정 | 운영자 이메일 목록 | 제품 담당 |
| 디스크 암호화 | LUKS 또는 클라우드 볼륨 암호화 | 운영 정책 |

결정이 필요한 설계 선택:

- **Caddy vs nginx**: 서버에 이미 nginx가 있으면 nginx를 쓰고 certbot을 붙인다. 새로 만드는 서버면 Caddy가 인증서 갱신과 설정이 단순하다.
- **계정 발급 방식**: 현재는 서버에서 CLI로만 계정을 만든다. 공개 가입이 필요하면 별도 과제다(7장 후속 작업).
- **DB 암호화**: 애플리케이션 수준 암호화는 없다. 디스크 암호화와 파일 권한으로 보호한다.

## 5. 서버 요구사항

- CPU 1코어 이상, RAM 1 GB 이상(Argon2 검증이 순간적으로 CPU·메모리를 쓴다), 디스크 20 GB 이상
- 64비트 Linux. glibc 기반 배포판(Ubuntu/Debian) 권장
- 고정 공인 IP, 80/443 인바운드, 아웃바운드 80/443(인증서 발급)
- NTP 활성화: `timedatectl set-ntp true`, `timedatectl`에서 `System clock synchronized: yes` 확인
- 루트가 아닌 서비스 계정(`strokespan`)과 전용 디렉터리
- Rust 빌드 도구(서버에서 직접 빌드하는 경우) 또는 다른 머신에서 만든 바이너리

권장 디렉터리:

```text
/home1/strokespan/bin/strokespan-center      # 바이너리
/home1/strokespan/config/center.key            # Ed25519 서명 키 (0600)
/home1/strokespan/data/center.sqlite     # 데이터베이스 (+ -wal, -shm)
/var/backups/strokespan/              # 로컬 백업
```

## 6. 단계별 구축 절차

### 6.1 0단계 · 사전 준비

1. DNS에 `center.example.com` A 레코드를 서버 IP로 추가한다.
2. 클라우드 보안그룹/방화벽에서 80, 443만 허용하고 8080은 닫는다. SSH는 관리 대역으로 제한한다.
3. 서버 시간 동기화를 켠다.

```bash
# ufw를 쓰는 서버라면 (SSH 규칙을 먼저 넣어 잠기지 않게 한다)
sudo ufw allow from 203.0.113.0/24 to any port 22 proto tcp
sudo ufw allow 80/tcp
sudo ufw allow 443/tcp
sudo ufw enable
sudo ufw status verbose
```

4. 서비스 계정과 디렉터리를 만든다.

```bash
sudo useradd --system --home /var/lib/strokespan --shell /usr/sbin/nologin strokespan
sudo install -d -o strokespan -g strokespan -m 0750 /var/lib/strokespan
sudo install -d -o strokespan -g strokespan -m 0700 /etc/strokespan
sudo install -d -o strokespan -g strokespan -m 0700 /var/backups/strokespan
```

### 6.2 1단계 · 스테이징 구축

태그가 붙은 소스를 서버에서 빌드한다. 서버에 Rust가 없다면 빌드 머신에서 같은 배포판·같은 glibc로 만들어 옮긴다. 다른 배포판에서 만든 바이너리는 glibc 불일치로 실행되지 않을 수 있다.

```bash
sudo apt-get update
sudo apt-get install -y build-essential pkg-config curl git sqlite3
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
. "$HOME/.cargo/env"

git clone --depth 1 --branch v0.1.0-preview.2 https://github.com/organic4597/strokespan.git
cd strokespan
cargo build --release --locked -p strokespan-center
sudo install -o root -g root -m 0755 target/release/strokespan-center /home1/strokespan/bin/strokespan-center
strokespan-center --help
```

서명 키와 데이터베이스는 처음 실행할 때 정해진 경로에 만든다. 키 파일은 `load_key`가 없으면 자동 생성하고 권한 `0600`으로 저장한다.

```bash
sudo -u strokespan /home1/strokespan/bin/strokespan-center \
  --database /home1/strokespan/data/center.sqlite \
  --key /home1/strokespan/config/center.key \
  add-user operator@example.com
# 비밀번호는 12바이트 이상, 화면에 남지 않게 입력
```

계정 추가는 대화형이므로 SSH TTY에서 실행한다. 자동화 파이프라인에는 넣지 않는다.

`/etc/systemd/system/strokespan-center.service`를 만든다(부록 A). 그다음:

```bash
sudo systemctl daemon-reload
sudo systemctl enable --now strokespan-center
systemctl status strokespan-center --no-pager
curl -fsS http://127.0.0.1:8080/healthz   # ok
ss -lntp | grep 8080                      # 127.0.0.1:8080 이어야 함
```

역방향 프록시를 설정한다(Caddy는 부록 B, nginx는 부록 C). Caddy를 새로 설치하는 경우:

```bash
sudo apt-get install -y debian-keyring debian-archive-keyring apt-transport-https curl
curl -1sLf 'https://dl.cloudsmith.io/public/caddy/stable/gpg.key' | sudo gpg --dearmor -o /usr/share/keyrings/caddy-stable-archive-keyring.gpg
curl -1sLf 'https://dl.cloudsmith.io/public/caddy/stable/debian.deb.txt' | sudo tee /etc/apt/sources.list.d/caddy-stable.list
sudo apt-get update
sudo apt-get install -y caddy
```

Caddyfile을 배치하고 `sudo systemctl reload caddy`. 인증서 발급은 80/443이 열려 있어야 한다.

스테이징 검증:

```bash
curl -fsS https://center.example.com/healthz                  # ok
curl -s -o /dev/null -w '%{http_code}\n' \
  -X POST https://center.example.com/v1/auth/login \
  -H 'Content-Type: application/json' \
  -d '{"email":"nobody@example.com","password":"wrong-password"}'
# 401 (프록시·TLS·서비스가 모두 동작한다는 뜻)
curl -sI https://center.example.com/healthz | grep -i strict-transport-security
```

### 6.3 2단계 · 실제 연결 검증

1. 테스트 PC에서 호스트를 등록한다. `--listen`에는 **iPad가 도달할 수 있는 PC의 LAN IPv4**를 넣는다. `127.0.0.1`은 센터 검증을 통과하지만 iPad가 접속할 수 없다.

```powershell
.\pencil-display.exe --listen 192.168.1.50:45902 --monitor 1 `
  --center https://center.example.com --email operator@example.com --name "검증용 PC"
```

2. 호스트가 출력한 6자리 코드를 5분 안에 iPad에서 승인한다.
3. iPad에서 화면이 뜨고 펜 필압·기울기가 동작하는지 확인한다.
4. **서버 비경유 확인**: 스트리밍 중 서버 NIC 카운터를 60초 간격으로 두 번 읽어 증가 폭이 인증 트래픽 수준(수 KB)인지 확인한다.

```bash
cat /proc/net/dev | grep -E 'eth0|ens'
```

5. 호스트를 재시작해 새 코드가 발급되고, iPad에서 다시 승인해 연결되는지 확인한다.
6. 센터를 `systemctl stop`한 뒤 이미 연결된 세션이 계속 그려지는지 확인한다. 새 연결·재연결은 실패해야 정상이다.

### 6.4 3단계 · 운영 전환

1. DNS TTL을 낮춘 뒤 운영 도메인으로 전환한다.
2. 운영 계정을 만든다. 계정마다 이메일을 분리하고, 공용 계정을 만들지 않는다.
3. 백업 타이머를 켜고 1회 수동 백업·복구를 연습한다(8장).
4. 모니터링 프로브를 등록한다(9장).
5. 이전 프리뷰 호스트가 있으면 새 빌드로 교체한다. 센터는 하위 호환이 필요 없다(호스트는 실행마다 재등록).
6. 릴리스 노트와 README에 센터 주소와 계정 발급 절차를 적는다.

## 7. 보안 설계와 남은 위험

적용되는 통제:

- 전 구간 HTTPS. 센터는 127.0.0.1에만 바인딩하고 프록시에서 TLS를 종료한다.
- 비밀번호 Argon2id, 로그인 토큰은 SHA-256 해시로만 저장, 12시간 만료.
- 로그인 시도 제한: 이메일당 분당 5회, 전체 분당 30회. 등록·코드 교환·티켓 발급도 계정당 분당 제한.
- 기기 코드 6자리, 5분 만료, 1회용, 같은 계정만 교환 가능.
- 티켓 Ed25519 서명, 호스트 id·TLS 지문 바인딩, 90초 연결 창, 1시간 세션, nonce 재사용 차단.
- 호스트는 티켓을 로컬에서만 검증한다. 스트리밍 중 서버 조회 없음.
- 등록 가능한 호스트 주소는 사설/링크로컬/루프백 IPv4로 제한된다. 공인 IP나 도메인을 등록할 수 없다.
- 요청 본문 8 KB 제한, 리다이렉트 없음.

남은 위험과 대응:

| 위험 | 영향 | 대응 |
| --- | --- | --- |
| 센터 서명 키 유출 | 새 티켓 위조 가능 | 키 오프라인 보관, 유출 시 즉시 교체·호스트 재등록 |
| 운영자 계정 탈취 | 기기 등록·해지 가능 | 관리자별 계정, 강한 비밀번호, SSH 키 제한 |
| 비밀번호 대입 | 계정 탈취 | 앱 제한 + 프록시 단위 IP 제한/fail2ban |
| DB 파일 유출 | 이메일·해시·LAN 주소 노출 | 디스크 암호화, 0600 권한, 백업 암호화 |
| 서버 다운 | 신규 연결·재연결 불가 | 기존 세션은 유지, 수동 LAN 링크 모드는 계속 사용 가능 |
| 시계 오차 | 티켓 검증 실패 | NTP 필수, 오차 30초 초과 시 경보 |
| 로그에 민감정보 | 개인정보 노출 | 프록시 로그는 오류 수준, 본문 미기록 |

서버는 미디어를 중계하지 않으므로 화면·필기 내용을 저장하지 않는다. DB에 남는 것은 이메일, 비밀번호 해시, 호스트 이름·LAN 주소·TLS 지문, 로그인 토큰 해시, 기기 코드 해시다.

## 8. 백업과 복구

매일 새벽 SQLite 온라인 백업을 만든다. WAL 모드에서도 `.backup`은 일관된 스냅샷을 만든다. 단순 파일 복사는 피한다.

부록 D의 스크립트와 타이머를 설치한다. 보관 기간은 로컬 14일, 오프사이트 30일을 기본으로 한다. 오프사이트 사본은 암호화해 업로드한다.

복구 절차:

```bash
sudo systemctl stop strokespan-center
sudo -u strokespan cp /var/backups/strokespan/center-YYYY-MM-DD.sqlite /home1/strokespan/data/center.sqlite
sudo -u strokespan rm -f /home1/strokespan/data/center.sqlite-wal /home1/strokespan/data/center.sqlite-shm
sudo systemctl start strokespan-center
curl -fsS http://127.0.0.1:8080/healthz
```

복구 후 영향:

- 백업 시점 이후 발급된 로그인 토큰·기기 코드는 사라진다. 사용자는 다시 로그인하고 호스트는 다시 등록한다.
- 백업에 남아 있던 로그인 토큰은 만료 전까지 유효하다. 유출이 의심되는 복구라면 `logins` 테이블을 비운다.

복구 훈련은 월 1회, 스테이징에서 실제로 수행하고 소요 시간을 기록한다.

## 9. 모니터링과 경보

최소 프로브:

| 항목 | 방법 | 경보 기준 |
| --- | --- | --- |
| HTTPS 상태 | `GET /healthz` 200 + 본문 `ok` | 2회 연속 실패 |
| 프로세스 | `systemctl is-active strokespan-center` | inactive/failed |
| 인증서 만료 | 프록시 로그 또는 `openssl s_client` | 14일 이내 |
| 디스크 | `df -h /var/lib/strokespan` | 80% 초과 |
| DB 크기 | `du -h center.sqlite*` | 30일간 2배 증가 |
| 시계 | `timedatectl show -p NTPSynchronized` | no |
| 5xx 비율 | 프록시 접근 로그 | 분당 1% 초과 |
| 로그인 429 급증 | 프록시 로그 | 분당 50건 초과 |

로그는 systemd journal과 프록시 로그로 충분하다. 본문·헤더·토큰을 남기지 않는다. 향후 `/metrics` 엔드포인트를 추가하면 대시보드로 확장한다(11장).

## 10. 업데이트와 롤백

```bash
# 새 태그 소스에서 빌드
git fetch --tags && git checkout vX.Y.Z
cargo build --release --locked -p strokespan-center

# 교체 (다운타임 수 초)
sudo systemctl stop strokespan-center
sudo install -o root -g root -m 0755 target/release/strokespan-center /home1/strokespan/bin/strokespan-center
sudo systemctl start strokespan-center
curl -fsS http://127.0.0.1:8080/healthz
```

롤백은 이전 바이너리를 보관했다가 되돌린다. 현재 스키마는 `CREATE TABLE IF NOT EXISTS`만 사용하므로 이전 바이너리로 되돌려도 테이블이 깨지지 않는다. 이후 컬럼 변경이 생기면 명시적 마이그레이션과 백업을 먼저 수행한다.

배포 전 체크:

- [ ] `cargo test --locked --workspace -- --test-threads=1` 통과
- [ ] 태그와 바이너리 버전 일치
- [ ] DB 백업 1회 생성
- [ ] 스테이징에서 로그인·코드·티켓 흐름 확인
- [ ] 롤백 바이너리 보관

## 11. 현재 코드의 한계와 후속 작업

운영에 들어가기 전에 코드로 메워야 할 항목이다.

| 우선순위 | 항목 | 이유 |
| --- | --- | --- |
| P0 | Linux용 `strokespan-center` 릴리스 아티팩트 | 지금은 서버에서 직접 빌드해야 한다. Release 워크플로에 ubuntu job 추가 권장 |
| P0 | 비밀번호 재설정 CLI (`set-password`) | 현재는 계정 삭제 후 재생성만 가능 |
| P1 | 계정 삭제 CLI (`remove-user`) | SQL 수작업을 없앤다 |
| P1 | 구조화 감사 로그(성공/실패, 계정 id, IP) | 미디어·토큰 없이 운영 추적 |
| P1 | `/metrics` (Prometheus) | 상태 점검 자동화 |
| P1 | 프록시 단위 IP rate limit·fail2ban 템플릿 | 분산 대입 완화 |
| P2 | 외부 릴레이 | 원격 접속 요구가 확정되면 별도 설계 |
| P2 | PostgreSQL·다중 인스턴스 | 계정 규모가 커질 때 |

운영 중 수동 절차(도구가 생기기 전까지):

```bash
# 계정 삭제: 참조 행을 먼저 지운다.
sudo -u strokespan sqlite3 /home1/strokespan/data/center.sqlite <<'SQL'
BEGIN;
DELETE FROM logins WHERE owner=(SELECT id FROM users WHERE email='user@example.com');
DELETE FROM hosts  WHERE owner=(SELECT id FROM users WHERE email='user@example.com');
DELETE FROM users  WHERE email='user@example.com';
COMMIT;
SQL

# 기기 해지(모든 로그인 세션 종료): 앱의 DELETE /v1/devices/{id} 대신 SQL
DELETE FROM hosts WHERE id='<host_id>';

# 로그인 세션 전체 무효화
DELETE FROM logins;
```

키 교체:

```bash
sudo systemctl stop strokespan-center
sudo mv /home1/strokespan/config/center.key /home1/strokespan/config/center.key.old
sudo systemctl start strokespan-center   # 새 키 자동 생성
```

키를 바꾸면 발급된 티켓이 모두 무효가 된다. 호스트는 다음 실행 때 새 공개키를 받아 재등록하므로 별도 조치가 필요 없다. 로그인 세션은 DB에 있으므로 유지된다.

## 12. 수용 기준

| 항목 | 통과 기준 |
| --- | --- |
| TLS | 공인 인증서로 HTTPS 200, HSTS 헤더 존재, HTTP→HTTPS 전환 |
| 노출면 | 외부에서 8080 접근 불가, 80/443만 열림, SSH 제한 |
| 인증 | 잘못된 비밀번호 401, 6회째 429, 12시간 뒤 토큰 만료 |
| 등록 | 호스트 등록 시 6자리 코드 발급, 5분 뒤 교환 실패 |
| 티켓 | 90초 뒤 연결 실패, 재사용 실패, 다른 계정 교환 실패, 지문 불일치 실패 |
| 직접 연결 | 센터를 거치지 않고 화면·펜 동작, 서버 NIC 증가량이 인증 수준 |
| 장애 | 센터 중지 중 기존 세션 유지, 신규 연결만 실패 |
| 복구 | 백업에서 복원 후 healthz 200, 로그인·등록 재동작 |
| 재시작 | 호스트 재시작 시 새 코드, 재승인 후 연결 |
| 시계 | NTP 동기화 yes, 티켓 검증 정상 |

## 부록 A · systemd 유닛

`/etc/systemd/system/strokespan-center.service`:

```ini
[Unit]
Description=StrokeSpan login center
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=strokespan
Group=strokespan
UMask=0077
ExecStart=/home1/strokespan/bin/strokespan-center \
  --database /home1/strokespan/data/center.sqlite \
  --key /home1/strokespan/config/center.key \
  serve --listen 127.0.0.1:8080
Restart=on-failure
RestartSec=2
NoNewPrivileges=true
PrivateTmp=true
PrivateDevices=true
ProtectSystem=strict
ProtectHome=true
ProtectKernelTunables=true
ProtectKernelModules=true
ProtectControlGroups=true
ReadWritePaths=/var/lib/strokespan
CapabilityBoundingSet=
AmbientCapabilities=
RestrictAddressFamilies=AF_INET AF_INET6
RestrictNamespaces=true
LockPersonality=true
MemoryDenyWriteExecute=true
SystemCallFilter=@system-service
SystemCallErrorNumber=EPERM
LimitNOFILE=8192

[Install]
WantedBy=multi-user.target
```

`MemoryDenyWriteExecute`는 SQLite와 Rust 런타임에서 문제없이 동작한다. 커널·배포판에서 서비스 시작이 거부되면 이 항목만 먼저 제거해 원인을 분리한다.

## 부록 B · Caddyfile

`/etc/caddy/Caddyfile`:

```caddyfile
center.example.com {
	encode zstd gzip

	request_body {
		max_size 16KB
	}

	header {
		Strict-Transport-Security "max-age=31536000; includeSubDomains"
		X-Content-Type-Options "nosniff"
		Referrer-Policy "no-referrer"
		-Server
	}

	reverse_proxy 127.0.0.1:8080 {
		header_up X-Real-IP {remote_host}
	}

	log {
		output file /var/log/caddy/strokespan-center.log {
			roll_size 10MiB
			roll_keep 5
		}
		format json
		level ERROR
	}
}
```

`request_body` 지시자는 Caddy 2.7 이상에서 동작한다. 버전이 낮으면 제거하고 nginx를 쓰거나 Caddy를 올린다.

## 부록 C · nginx 대안

이미 nginx와 certbot을 운영 중인 경우:

```nginx
server {
    listen 80;
    server_name center.example.com;
    return 301 https://$host$request_uri;
}

server {
    listen 443 ssl http2;
    server_name center.example.com;

    ssl_certificate     /etc/letsencrypt/live/center.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/center.example.com/privkey.pem;
    add_header Strict-Transport-Security "max-age=31536000; includeSubDomains" always;
    add_header X-Content-Type-Options nosniff always;
    add_header Referrer-Policy no-referrer always;
    server_tokens off;

    client_max_body_size 16k;

    location / {
        proxy_pass http://127.0.0.1:8080;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto https;
        proxy_read_timeout 15s;
        proxy_send_timeout 15s;
    }

    access_log /var/log/nginx/strokespan-center.access.log;
    error_log  /var/log/nginx/strokespan-center.error.log warn;
}
```

인증서 갱신은 `certbot.timer`가 처리한다. 갱신 후 `systemctl reload nginx`.

## 부록 D · 백업 스크립트와 타이머

`/usr/local/sbin/strokespan-backup`:

```bash
#!/usr/bin/env bash
set -euo pipefail
DB=/home1/strokespan/data/center.sqlite
OUT=/var/backups/strokespan
STAMP=$(date +%F)
umask 077
sqlite3 "$DB" ".backup '$OUT/center-$STAMP.sqlite'"
find "$OUT" -name 'center-*.sqlite' -mtime +14 -delete
```

```bash
sudo chmod 0750 /usr/local/sbin/strokespan-backup
sudo chown root:strokespan /usr/local/sbin/strokespan-backup
```

`/etc/systemd/system/strokespan-backup.service`:

```ini
[Unit]
Description=StrokeSpan center SQLite backup

[Service]
Type=oneshot
User=strokespan
Group=strokespan
ExecStart=/usr/local/sbin/strokespan-backup
ReadWritePaths=/var/backups/strokespan
```

`/etc/systemd/system/strokespan-backup.timer`:

```ini
[Unit]
Description=Daily StrokeSpan center backup

[Timer]
OnCalendar=*-*-* 03:20:00
Persistent=true
RandomizedDelaySec=600

[Install]
WantedBy=timers.target
```

```bash
sudo systemctl daemon-reload
sudo systemctl enable --now strokespan-backup.timer
sudo systemctl start strokespan-backup.service
ls -l /var/backups/strokespan
```

오프사이트 업로드는 운영 정책에 맞는 도구(restic, rclone, 클라우드 스냅샷)를 붙인다. 전송 전 암호화하고, 복구 훈련 때 실제로 내려받아 검증한다.

## 부록 E · 자주 쓰는 명령

```bash
# 상태
systemctl status strokespan-center --no-pager
journalctl -u strokespan-center -n 100 --no-pager
curl -fsS https://center.example.com/healthz

# 데이터 확인
sudo -u strokespan sqlite3 /home1/strokespan/data/center.sqlite \
  'SELECT (SELECT count(*) FROM users) users,
          (SELECT count(*) FROM hosts) hosts,
          (SELECT count(*) FROM logins
             WHERE expires>CAST(strftime("%s","now") AS INTEGER)) active_logins;'

# 계정 추가
sudo -u strokespan /home1/strokespan/bin/strokespan-center \
  --database /home1/strokespan/data/center.sqlite \
  --key /home1/strokespan/config/center.key \
  add-user new@example.com

# 백업 즉시 실행
sudo systemctl start strokespan-backup.service

# 서비스 재시작
sudo systemctl restart strokespan-center
```

## 부록 F · 운영 체크리스트

구축:

- [ ] 도메인 A 레코드, 80/443 인바운드, 8080 차단
- [ ] NTP 동기화 확인
- [ ] 전용 계정·디렉터리·권한(0700/0750)
- [ ] 태그 소스로 빌드, 바이너리 버전 기록
- [ ] `add-user`로 운영자 계정 생성
- [ ] systemd 유닛 적용·자동 시작
- [ ] 프록시 TLS·HSTS·본문 제한
- [ ] `/healthz` 외부 200 확인

검증:

- [ ] Windows 호스트 등록 → 6자리 코드 → iPad 승인 → 직접 연결
- [ ] 센터 NIC 증가량이 인증 트래픽 수준
- [ ] 90초 만료·1회용·지문 불일치 거부
- [ ] 6회째 로그인 429
- [ ] 센터 중지 중 기존 세션 유지
- [ ] 호스트 재시작 후 재등록

운영:

- [ ] 일일 백업 + 오프사이트 사본
- [ ] 월 1회 복구 훈련 기록
- [ ] 인증서·디스크·시계·5xx 프로브
- [ ] 관리자 계정 분리, 퇴사자 계정 삭제
- [ ] 키 교체 절차 문서화·연습
- [ ] 릴리스마다 테스트·백업·롤백 바이너리 확보
