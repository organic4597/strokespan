# 운영과 배포

`develop`은 통합·베타 브랜치이고 `main`의 코드는 검증된 정식 버전을 유지합니다. README와 가이드는 베타 사용자를 위해 먼저 갱신할 수 있습니다.

베타는 같은 커밋에서 Windows ZIP, Mac DMG, Linux 센터 압축 파일, iPad IPA를 빌드하고 SHA-256을 확인해 GitHub Pre-release로 게시합니다. 이전 IPA를 이월하지 않습니다. 실기기 점검 후 정식으로 승격합니다.

다운로드 센터의 버전 갱신과 로그인 센터 실행 파일 교체는 서로 다른 작업입니다. 운영 반영 시 DB, 서명 키, 계정과 등록 정보를 보존합니다.

[릴리스 정책](https://github.com/organic4597/strokespan/blob/main/docs/RELEASE-POLICY.md)
