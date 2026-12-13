# StrokeSpan 0.4 무드라이버(안 A) + VB-CABLE 마이크 연동 구현 계획서

**작성일:** 2026-12-13  
**기준 브랜치/커밋:** `develop` @ `6fc7c52` (로컬에 `windows_mf.cpp` GPU TDR 수정 및 `STROKESPAN_DISABLE_HW_VIDEO=1` 스위치 적용 상태)  
**보존 브랜치:** `feat/streaming-v05` (0.5 커스텀 가상 드라이버 3종·브로커·테스트 MSI 원형 보존)

---

## 1. 배경 및 목표

### 왜 안 A(무드라이버 0.4 + VB-CABLE 연동)로 전환하는가
- 커스텀 커널 드라이버(`Mic` WaveRT, `Pen` VHF HID)와 UMDF2 `Display`(IDD)를 일반 사용자 PC에 배포하려면 **사업자 EV 코드 서명 인증서 + Microsoft Partner Center Attestation/WHQL 서명**이 필수다.
- 반면 0.4의 핵심 가치인 **하드웨어 H.264/HEVC 저지연 스트리밍**, **beta.19 DXGI+병렬 JPEG 최적화**, **PC→iPad 오디오 미러링**, **합성 펜·Smart 입력·주석**은 커널 드라이버와 드라이버 서명 없이 **`pencil-display.exe` 단독**으로 동작한다.
- **iPad → PC 마이크 입력**은 이미 Microsoft 정식 서명된 무료 가상 오디오 케이블(**VB-CABLE**)의 출력 장치(`CABLE Input`)로 `MIC1` PCM을 재생하는 유저모드 WASAPI 경로를 추가함으로써, **자체 커널 드라이버·EV 서명·`testsigning` 없이** 실사용 가능하게 구현한다.

### 목표 (0.4 릴리스 범위)
1. 0.5 가상 드라이버 작업물은 `feat/streaming-v05`(및 필요 시 `feat/drivers-v05`) 브랜치에 손실 없이 보존한다.
2. `develop`을 **드라이버·브로커 의존성이 없는 순수 0.4 코드베이스**로 정리한다.
3. Windows 0.4 하드웨어 H.264/HEVC 인코더(`src/video/windows_mf.cpp`)의 GPU 리셋(`nvlddmkm` 153) 및 지연 문제를 실기기에서 검증·안정화한다.
4. Windows 호스트에 **VB-CABLE 기반 iPad 마이크 입력 출력기**를 추가해, 기존 iPad 앱의 `MIC1`/`MOK1` 프로토콜과 동의 UI를 수정 없이 그대로 동작시킨다.
5. `cargo fmt`, `cargo clippy -D warnings`, `cargo test`, 3-OS CI + iPad IPA 빌드를 모두 통과시킨다.

### 비목표 (이번 0.4 범위에서 제외)
- 커스텀 IDD 가상 확장 모니터, 커스텀 WaveRT/VHF 드라이버, `StrokeSpanBroker` Windows 서비스, 테스트 서명 MSI 배포 (`feat/streaming-v05`에 유지).
- VB-CABLE 자동 다운로드·무단 설치 (사용자가 공식 배포판에서 직접 설치하고, StrokeSpan은 감지·안내만 수행).
- 운영 서버(101) 변경.

---

## 2. 기능 범위 요약 (0.4 무드라이버 + VB-CABLE)

| 기능 | 0.4 지원 여부 | 동작 방식 |
|---|---|---|
| H.264 / HEVC 하드웨어 스트리밍 | **지원** | Windows D3D11 + Hardware MFT / macOS VideoToolbox / iPad VideoToolbox (`VID1`, 자동 JPEG 폴백) |
| DXGI + 4-스레드 병렬 JPEG 폴백 | **지원** | `STROKESPAN_DISABLE_HW_VIDEO=1` 또는 HW 미지원/실패 시 자동 진입 |
| USB V2 유선 직결 / Wi-Fi 연결 | **지원** | 기존 암호화 페어링·자동 재연결 유지 |
| PC → iPad 오디오 미러링 | **지원** | Windows WASAPI Loopback (`AUD1`) |
| **iPad → PC 마이크 입력** | **지원 (선택)** | **VB-CABLE(`CABLE Input`) 감지 시 `MOK1` 활성화 → WASAPI 재생 → PC 앱에서 `CABLE Output`을 마이크로 선택** |
| 펜 / 터치 / Smart 입력 / 주석 | **지원** | Windows 합성 펜(`CreateSyntheticPointerDevice`) + 마우스/Smart 입력 |
| 가상 확장 모니터 / 커널 VHF 호버·지우개 | 보류 (`v0.5`) | 정식 드라이버 서명 확보 후 `feat/streaming-v05`에서 재개 |

---

## 3. 단계별 실행 계획

### Phase 0 — 브랜치 보존 및 0.4 기준선 확정
- [ ] **0.1 드라이버 브랜치 보존 확인**: `origin/feat/streaming-v05`가 `6fc7c52`와 일치하는지 확인하고, 필요 시 `feat/drivers-v05` 백업 브랜치를 생성·푸시해 0.5 드라이버/인스톨러 자산을 영구 보존한다.
- [ ] **0.2 현재 작업분 커밋/검증**: 이미 수정한 `windows_mf.cpp` / `native.rs` / `mod.rs` / `session.rs` 변경을 먼저 실기기에서 검증한 뒤 0.4 브랜치(`develop`)의 첫 번째 수정 커밋으로 확정한다.

### Phase 1 — Windows 0.4 H.264/HEVC 실기기 검증 (최우선 게이트)
> 드라이버를 걷어내기 전에, 현재 로컬에서 빌드한 `pencil-display.exe`로 GPU 리셋과 지연 문제가 해결됐는지 실기기 근거를 확보한다.

- [ ] **1.1 Step 1 기준선 측정 (`STROKESPAN_DISABLE_HW_VIDEO=1`)**:
  - 사용자 일반 PowerShell(`Default` 데스크톱)에서 구버전 `pencil-display.exe` 종료 후 JPEG 경로 USB 연결.
  - 화면 꺼짐 없음, 기준 체감 지연/FPS 확인, 로그(`verify-step1-jpeg.log`) 확인.
- [ ] **1.2 Step 2 수정된 H.264 경로 측정**:
  - `STROKESPAN_DISABLE_HW_VIDEO` 해제 후 USB 연결.
  - 확인 항목:
    1. Windows 화면 꺼짐·깜빡임 **0회** 및 System 이벤트 로그 `nvlddmkm` Event ID `153` / `Display` `4101` 신규 발생 **0건**
    2. stderr에 `[video/mf] opened h264 ... mft="NVIDIA H.264 Encoder MFT" low_latency=1` 출력
    3. `video fallback` / 반복 `video:idr` 없이 부드러운 60 FPS 동작 및 체감 지연 개선 확인
- [ ] **1.3 문제 발견 시 추가 튜닝**:
  - 만약 iPad VideoToolbox 디코더(`H264Decoder.swift`)가 `AUD(0x09)` NAL 또는 백프레셔로 `video:jpeg`를 요청하면, 로그 근거를 바탕으로 `windows_mf.cpp` 또는 `session.rs`를 최소 수정하고 재측정한다.
- [ ] **1.4 데스크톱 UI 테스트 포함 전체 테스트 확인**:
  - 사용자 일반 PowerShell에서 `cargo test --locked --workspace -- --test-threads=1` 실행해 `capture`, `mouse_click`, `pen_drag_diag`, `pen_injection` 포함 전체 통과 확인.

### Phase 2 — 0.5 커스텀 드라이버·브로커 제거 (`develop` 정리)
- [ ] **2.1 드라이버/인스톨러/워크플로 파일 제거** (`feat/streaming-v05`에는 그대로 유지):
  - `drivers/` 디렉터리 제거
  - `installer/` 디렉터리 제거 (드라이버 랩 MSI)
  - `.github/workflows/drivers.yml` 제거
  - `.github/workflows/ci.yml`에서 `driver-lab` 잡과 `drivers_only` 입력 제거
- [ ] **2.2 Rust/C++ 브로커 코드 제거**:
  - `src/broker.rs`, `src/broker.cpp` 삭제
  - `build.rs`: `src/broker.cpp` 컴파일 및 `advapi32` 링크 제거 (`src/video/windows_mf.cpp`만 유지)
  - `src/lib.rs`, `src/main.rs`: `mod broker;`, `display_lease()` 호출 제거 (앱 시작 시 Windows SCM/NamedPipe 조회 완전 제거)
  - `src/session.rs`, `src/usb_runtime.rs`: `crate::broker::pen(...)` 및 `POK1` VHF 파이프 분기 제거 (`PenDevice` 합성 입력 경로로 단순화)
- [ ] **2.3 버전 및 메타데이터 정리**:
  - `Cargo.toml`, `ipad/PencilDisplay/Info.plist`, `ipad/PencilDisplay.xcodeproj/project.pbxproj`, `.github/workflows/release.yml` 버전을 0.4 릴리스 라인(`0.4.0-beta.1` → 실측 완료 후 `0.4.0`, iPad build `20`)으로 통일.
  - `README.md`, `CHANGELOG.md`에서 테스트 서명 드라이버 안내를 분리하고 0.4 무드라이버 + VB-CABLE 선택 연동 안내로 정리.

### Phase 3 — VB-CABLE 기반 iPad → PC 마이크 입력 연동 구현
> iPad 앱 코드(`Microphone.swift`, `MicrophonePolicy.swift`, `MIC1`/`MOK1` 계약)는 변경 없이 100% 재사용한다.

#### 3.1 오디오 출력 아키텍처 (`src/audio.rs`)
- [ ] **출력 장치 탐색 및 안전 정책**:
  - `pub struct MicOutputDevice { pub name: String, pub is_virtual_cable: bool }` 및 `pub fn list_mic_output_devices() -> Vec<MicOutputDevice>` 구현 (Windows `cpal::default_host().output_devices()`).
  - **가상 케이블 화이트리스트 자동 감지**:
    - 사용자가 장치를 명시 지정하지 않은 경우(`None`), 아래 패턴과 일치하는 출력 장치만 자동 선택한다 (일반 스피커/헤드셋 자동 선택 금지 → 하울링 방지):
      1. `cable input` (VB-Audio Virtual Cable 최우선)
      2. `voicemeeter input` / `voicemeeter aux input` / `virtual audio cable`
  - **에코/루프백 충돌 방지 가드**:
    - `default_output_device()`의 이름과 선택된 마이크 출력 장치 이름이 같으면(사용자가 실수로 `CABLE Input`을 Windows 기본 스피커로 지정한 상태), `audio_mirror` WASAPI 루프백과 무한 피드백 루프가 발생하므로 자동 연결을 차단하고 명확한 경고 로그를 출력한다.
- [ ] **저지연 WASAPI 재생기 (`Microphone` 리팩터링)**:
  - 기존 `Microphone(Option<std::fs::File>)`를 전용 재생 스레드(`strokespan-mic-out`) + bounded 링 버퍼(`Arc<Mutex<MicRing>>`) 기반 `Microphone`으로 교체.
  - **입력 계약 유지**: `MIC1` 1932바이트(12B 헤더 `MIC1` + 48000Hz + 1ch + PCM16 + 1920B payload = 960샘플 = 20ms) 엄격 검증 유지.
  - **링 버퍼 정책**:
    - 용량: 120ms (5,760 mono 샘플)
    - 프리버퍼(재생 시작 임계): **40ms (2청크)** — 지터 흡수
    - 언더런: 즉시 무음(`0`) 출력 후 재프리버퍼 대기
    - 무응답 타임아웃: 마지막 유효 패킷 후 **100ms** 경과 시 자동 무음 전환 및 버퍼 비움 (iPad 마이크 OFF/잠금/연결 끊김 시 잔향 방지)
    - 오버플로: 오래된 샘플을 드롭해 지연 누적 방지
  - **출력 포맷·채널·샘플레이트 적응**:
    - 장치의 `supported_output_configs()`에서 **48kHz** 설정을 최우선 선택(실패 시 `default_output_config()`).
    - `SampleFormat`: `F32`, `I16`, `U16` 모두 지원.
    - 채널: mono 입력을 1ch 그대로 또는 2ch+ 장치의 L/R(채널 0, 1)에 복제(나머지 채널 0).
    - 48kHz 미지원 장치(예: 44.1kHz 고정)인 경우 경량 선형 보간 리샘플러 적용.
  - **종료/드롭 정리**: `Drop` 시 중지 신호 전송 → 스레드 종료 및 `cpal::Stream` 즉시 드롭.

#### 3.2 세션·설정·UI 연동
- [ ] **`SessionBackend` (`src/session.rs`, `src/usb_runtime.rs`, `src/host.rs`)**:
  - `SessionBackend`에 `fn mic_enabled(&self) -> bool { false }`와 `fn mic_output_device(&self) -> Option<String> { None }` 추가.
  - `session.rs`와 `usb_runtime.rs`에서 `Microphone::open(mic_offered, backend.mic_enabled(), backend.mic_output_device().as_deref())` 호출 → 성공 시에만 `MOK1` 전송.
  - CLI (`src/host.rs`): `--mic-device <NAME>`(출력 장치 수동 지정), `--no-mic`(비활성화) 옵션 추가.
- [ ] **프로필 & GUI 설정 (`src/profile.rs`, `src/gui.rs`)**:
  - `Profile`에 하위 호환 필드 추가(`#[serde(default)]`):
    - `pub mic_input_enabled: bool` (기본 `true` — 가상 케이블 감지 시에만 실제 활성)
    - `pub mic_output_device: Option<String>` (기본 `None` = VB-CABLE 자동 감지)
  - `src/gui.rs` 설정 화면에 **"iPad 마이크 입력 (VB-CABLE)"** 섹션 추가:
    - 활성화 체크박스 + 출력 장치 선택 콤보박스(`자동 (VB-CABLE)` / 감지된 장치 목록) + 새로고침 버튼.
    - 상태 배지:
      - 감지됨: `준비됨: CABLE Input (VB-Audio Virtual Cable) — Discord/Zoom/녹음기에서 "CABLE Output"을 마이크로 선택하세요.`
      - 미감지: `가상 오디오 케이블 미감지 — iPad 마이크를 쓰려면 VB-CABLE(무료)을 설치하세요. 미설치 시에도 화면·펜·PC 오디오는 정상 동작합니다.`
    - `AppliedSettings` 비교에 마이크 설정 반영해 저장 시 호스트 재시작 안내가 일관되게 동작하도록 처리.

### Phase 4 — 자동 테스트·CI·실기기 검증 및 배포
- [ ] **4.1 단위/통합 테스트 추가**:
  - `src/audio.rs`:
    - `is_virtual_cable_name`: VB-CABLE / VoiceMeeter 허용, Realtek Speakers / Headphones 거부 검증
    - 루프백 충돌 차단 검증(마이크 출력 장치 == 기본 출력 장치일 때 거부)
    - `MicRing`: 40ms 프리버퍼링, 언더런 무음, 오버플로 지연 상한, 100ms 무응답 후 자동 무음 검증
    - 모노→스테레오 변환 및 48kHz→44.1kHz 선형 리샘플링 검증
  - `src/profile.rs` / `tests/profile.rs`: 구버전 `profile.json`(마이크 필드 없음) 로드 하위 호환 테스트
  - `tests/session.rs` / `tests/usb_runtime.rs`: `MOK1` 미지원 시 숨김, `MIC1` 길이 검증(1932B 외 거부) 회귀 확인
- [ ] **4.2 필수 품질 게이트**:
  ```powershell
  cargo fmt --all -- --check
  cargo clippy --locked --workspace --all-targets -- -D warnings
  cargo test --locked --workspace -- --test-threads=1
  ```
- [ ] **4.3 실기기 검증 및 기록 (`docs/testing/streaming-v04.md`)**:
  - **영상**: USB V2 / Wi-Fi × Windows(RTX 4070 SUPER) × H.264 / HEVC / JPEG(`STROKESPAN_DISABLE_HW_VIDEO=1`) 실측 (FPS, 체감 지연, `nvlddmkm` 153 / `4101` 0건).
  - **마이크 (VB-CABLE 설치)**:
    - iPad 동의 전·연결 직후 무음 확인 → 수동 ON → Windows 녹음기(`CABLE Output`) 녹음 및 음질·에코 확인 → OFF / iPad 잠금 / 재접속 시 즉시 무음 및 OFF 시작 확인.
  - **마이크 (VB-CABLE 미설치)**:
    - `MOK1` 미전송, iPad 마이크 버튼 미표시, 오류 없이 영상·펜·PC→iPad 오디오 정상 동작 확인.
  - **회귀**: 합성 펜, Smart 입력, 2손가락 스크롤, 주석, PC→iPad 오디오 미러링.
- [ ] **4.4 (선택) 무드라이버 단일 앱 인스톨러**:
  - 기본 배포는 무설치 `pencil-display.exe`(`strokespan-windows-x64.zip`)로 즉시 배포 가능.
  - 추후 원클릭 설치/제거 UX가 필요하면 커널 드라이버 없는 경량 앱 인스톨러(WiX MSI 또는 Inno Setup: 앱 파일 + 시작메뉴/바탕화면 바로가기 + VB-CABLE 안내 링크)를 별도 단계로 추가한다.

---

## 4. 리스크 및 대응

| 리스크 | 영향 | 대응 방안 |
|---|---|---|
| VB-CABLE이 Windows 기본 출력 장치로 자동 변경됨 (VB-CABLE 설치 직후 흔히 발생) | PC 소리가 안 들리거나 WASAPI 루프백과 무한 에코 발생 | 호스트가 `선택 출력 장치 == 기본 출력 장치`를 감지하면 마이크 출력을 자동 차단하고 GUI/로그에 "Windows 기본 스피커를 원래 장치로 되돌리세요" 안내 출력 |
| VB-CABLE 기본 샘플레이트가 44.1kHz로 설정된 PC | 48kHz PCM 그대로 재생 시 피치/속도 왜곡 | 48kHz 출력 포맷 우선 협상 + 48kHz 미지원 시 선형 리샘플링 자동 적용 |
| 0.4 H.264 실기기 테스트에서 iPad 디코더(`H264Decoder.swift`)가 `AUD(0x09)` NAL 또는 백프레셔로 JPEG 폴백 | H.264 미적용 | Phase 1에서 stderr의 `video control:` / `video fallback` 로그로 즉시 확인 후 최소 수정 |
| 0.5 드라이버 자산 유실 우려 | 추후 정식 서명 후 재작업 필요 | Phase 0에서 `feat/streaming-v05`(+ `feat/drivers-v05`) 보존 확인 후 `develop`에서만 정리 |

---

## 5. 작업 순서 요약 (승인 후 진행)

1. **Phase 1 선행 확인** — 사용자 PowerShell에서 방금 빌드한 `pencil-display.exe`로 H.264 수정본 실기기 USB 테스트 (화면 꺼짐 0 / 지연 개선 확인)
2. **Phase 0 + Phase 2** — `feat/streaming-v05` 보존 확인 → `develop`에서 드라이버/브로커 제거 및 0.4 정리 커밋
3. **Phase 3** — `src/audio.rs` VB-CABLE WASAPI 출력기 + `profile.rs`/`gui.rs`/`host.rs` 설정·UI 연동 구현
4. **Phase 4** — 단위/통합 테스트 + `fmt`/`clippy`/`test` + VB-CABLE 실기기 마이크 검증 + 결과 기록 및 푸시
