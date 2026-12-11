# 3-티어 아키텍처 및 직접 스트리밍 프로토콜

## 1. Zero-Relay 3-티어 설계
StrokeSpan은 인증과 미디어 전송을 철저히 분리합니다.

1. **인증센터 (`strokespan-center`)**
   - 계정 인증(`Argon2id`), 30일 미사용 만료 Refresh 토큰 가족 회전(`refresh`), 호스트 영속 토큰(`host_token`), Heartbeat(`endpoints`, `fingerprint`, `name`), 일회용 `Ed25519` 연결 티켓 발급만 담당합니다.
   - **화면 프레임과 펜 스트로크는 절대 서버를 거치지 않습니다.**
2. **데스크톱 호스트 (`pencil-display`)**
   - 자체 서명 ECDSA P-256 TLS 인증서와 개인키를 Windows DPAPI(`identity.bin`)에 암호화 보관합니다.
   - 일회용 티켓에 서명된 `host_id`·TLS 지문·만료 시각을 검증하고, 디스크 기반 `TicketStore`(`used_tickets`)로 재시작 후 티켓 재사용 공격까지 차단합니다.
3. **iPad 클라이언트 (`StrokeSpan`)**
   - `CenterSessionEngine`이 `origin`·`account`·`refreshToken`을 단일 Keychain 항목(`session.v2`)에 원자적으로 보관하며, 동시 토큰 갱신 요청을 하나로 병합합니다.
   - 호스트 접속 시 센터가 알려준 SHA-256 인증서 지문을 `URLSession` 레벨에서 직접 핀닝(`PinnedServer`)합니다.

---

## 2. 로컬 WSS 스트리밍 & 펜 백프레셔 안정화
- **화면 전송 (`Host → iPad`):** 픽셀 변경이 감지될 때만 JPEG 바이너리 프레임을 전송해 정지 화면 대역폭을 0에 가깝게 유지합니다.
- **펜·클릭 전송 (`iPad → Host`):** 512바이트 이하 경량 JSON 텍스트 프레임으로 전송합니다.
  ```json
  {"phase":"down","x":0.42,"y":0.31,"pressure":0.63,"tilt_x":-12.5,"tilt_y":7.0}
  {"phase":"down","x":0.42,"y":0.31,"pressure":0.0,"tilt_x":0.0,"tilt_y":0.0,"click":"left"}
  ```
- **백프레셔 내성:** 240Hz 펜 입력 중 일시적 Wi-Fi 버퍼 지연이 생겨도 연결을 끊지 않고 중간 `move` 샘플만 병합·드롭하며, `down`/`up`/클릭과 세션 종료 시 자동 펜 해제(`Stroke::release`)는 100% 보장합니다.
