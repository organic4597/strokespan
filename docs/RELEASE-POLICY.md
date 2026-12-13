# 브랜치 전략·릴리스 채널과 운영 반영

기준일: 2026-12-13

## 1. GitHub 브랜치 구조 (`main` / `develop`)

| 브랜치 | 용도 | 배포 채널 연결 |
| --- | --- | --- |
| **`main`** | **정식 배포(Release) 기준선** | 실기기 검증까지 통과한 안정 정식 태그(`v0.1.2`, `v0.2.0` 등)만 반영 |
| **`develop`** | **통합 개발 및 베타 검증 기준선** | 168(`/home1/strokespan-develop`) 개발 통합 브랜치. CI 통과 후 `vX.Y.Z-beta.N` 프리릴리스 발행 |
| **`feat/*`, `fix/*`** *(선택)* | 단기 기능/버그 작업 브랜치 | 작업 완료 및 CI 통과 즉시 `develop`으로 병합 후 삭제 |

- 일회성 날짜형 브랜치(`work/*-YYYYMMDD`)를 원격에 누적하지 않고, `develop`(개발·베타) ↔ `main`(정식 배포) 2계층으로 유지한다.
- 두 브랜치 모두 푸시 시 `.github/workflows/ci.yml` 3-OS(`ubuntu`, `windows`, `macos`) 검증을 수행한다.

## 2. 릴리스 채널

- **개발 (`develop`)**: 168 개발 서버에서 구현·자동 테스트를 수행한다. 101 운영 서버에서 직접 빌드·실험하지 않는다.
- **베타 (`vX.Y.Z-beta.N`)**: `develop` 커밋에서 같은 커밋의 호스트 2종, 센터 1종, 신규 iPad IPA를 모아 `SHA256SUMS.txt`를 생성하고 GitHub **Pre-release**로 게시한다.
  - `strokespan-release-sync.timer`가 최신 게시 릴리스(프리릴리스 포함)를 검증 후 `/home1/strokespan/data/releases`에 동기화하여 웹에서 즉시 설치·실기기 검증할 수 있게 한다.
  - 이전 릴리스의 구버전 IPA를 새 베타 기능 검증본으로 자동 이월하지 않는다.
- **정식 (`vX.Y.Z`, `main`)**: 베타에서 실기기 핵심 시나리오가 확인된 커밋을 `main`으로 fast-forward/병합하고 정식 GitHub Release 태그를 발행한다.

## 3. 101 운영 서버(`/home1/strokespan`) 반영 원칙

- 101 운영 서버의 모든 서비스 파일은 **`/home1/strokespan`** 아래에 둔다:
  - 바이너리: `/home1/strokespan/bin/strokespan-center`
  - SQLite DB: `/home1/strokespan/data/center.sqlite`
  - 다운로드 카탈로그: `/home1/strokespan/data/releases`
  - 서명 키: `/home1/strokespan/config/center.key`
- 배포 전 WD NAS(`/srv/nas/wd-1tb/service-backups/strokespan-center/latest`) 백업 무결성을 먼저 확인하고, GitHub Release 자산의 SHA-256 검증 후 재빌드 없이 바이너리만 교체한다.
- DB·서명 키·계정·세션·기기 등록은 보존하며, 장애 롤백 시에도 코드(바이너리)만 이전 릴리스로 되돌리고 DB는 자동 덮어쓰기하지 않는다.
