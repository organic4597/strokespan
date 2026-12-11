# 운영 서버 및 브랜치·릴리스 정책

## 1. 브랜치 구조
- **`main`**: 실기기 검증까지 마친 **정식 배포(Release)** 기준선.
- **`develop`**: 통합 개발 및 **베타 프리릴리스(`vX.Y.Z-beta.N`)** 기준선.

## 2. 릴리스 및 배포 원칙
- 모든 코드 개발·빌드·자동 테스트는 개발 환경과 GitHub Actions(Ubuntu / Windows / macOS)에서 수행합니다.
- 베타 및 정식 릴리스는 동일 커밋에서 빌드된 4종 호스트/센터 아카이브와 신규 iPad IPA를 `SHA256SUMS.txt`로 검증해 게시합니다.
- 운영 인증센터(`strokespan.pyochang.online`)는 `/home1/strokespan`(`bin/`, `data/`, `config/`) 표준 경로에서 재빌드 없이 검증된 릴리스 바이너리만 실행하며, 배포 전후 자동 무결성 백업을 유지합니다.
