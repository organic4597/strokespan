# Windows 로컬 Antigravity 개발·검증 인수인계 (2026-12-13)

이 문서는 Linux 개발 서버(168)에서 수행한 0.5 개발·CI 검증을 **Windows 실제 PC(로컬 GPU·실기기 환경)의 Antigravity**로 이어받아 디버깅·수정·실측하기 위한 인수인계 문서다.
이전 전체 맥락은 `docs/handoff/2026-12-13-streaming-v05.md`를 참고한다.

## 1. 현재 상태 (사실 기준)

| 항목 | 값 |
|---|---|
| 기준 브랜치 | `develop`, `feat/streaming-v05` (origin 동기화됨) |
| 최신 프리릴리스 | `v0.5.0-beta.1` → `8ea99e3` (GitHub prerelease 게시 완료, 테스트 서명 개발판) |
| 후속 P1 커밋 | `951a227` (브로커 `ERROR_SUCCESS_REBOOT_REQUIRED` 처리, 파이프 생성 5회 재시도 + 이벤트 로그, `lab/Drivers` CI 산출물 추가) |
| CI 상태 (`951a227`) | CI push(`49102108066`, Rust 3-OS + iPad IPA) 통과, `driver-lab`(`49102107184`) 통과 |
| 운영 서버 경계 | 101은 운영 서버이므로 건드리지 않음. Windows PC에서 로컬 개발·실측 후 `develop` 푸시 → GitHub Actions CI로 교차 검증 |

## 2. 최초 Windows 실기기 관찰 결과 (핵심 결함)

- **조건**: 0.5 가상 드라이버(MSI)를 **설치하지 않은 상태**에서 `pencil-display.exe`만 실행하고 iPad(`0.5.0 (19)`)와 **USB 유선 연결**.
- **관찰된 증상**:
  1. 유선 연결 순간 **Windows PC 화면 자체가 꺼졌다가 다시 복구됨** (GPU 드라이버 리셋 / TDR 의심).
  2. 연결 후 **화면이 매우 느리고 심한 지연 발생**.
- **원인 범위 1차 분리**:
  - 0.5 가상 드라이버(MSI/브로커)는 미설치 상태였으므로 드라이버 문제가 아님.
  - 드라이버 없이 USB 연결 시 새로 동작하는 경로는 **0.4 Windows 하드웨어 영상 인코더(`src/video/windows_mf.cpp`, D3D11 + VideoProcessor + Hardware MFT H.264/HEVC)** 다.
  - 이 코드는 지금까지 GitHub Actions에서 컴파일만 됐고 실제 Windows GPU에서 처음 실행됐다.

## 3. Windows 로컬 환경 준비

```powershell
# 1. 저장소 동기화
git fetch origin
git checkout develop
git pull --ff-only origin develop

# 2. 필수 도구 확인
rustc --version
cargo --version
where cl.exe
```

- 필수: Rust (`stable-x86_64-pc-windows-msvc`), Visual Studio Build Tools (C++17 / MSVC / Windows SDK).
- iPad: `v0.5.0-beta.1` 릴리스의 `StrokeSpan-iPad.ipa` (`0.5.0 (19)`) 설치.

## 4. 1순위 조사·수정 절차 (추측 금지, 근거 먼저 확보)

### Step 0 — 현재 PC 환경·TDR 로그 확보
코드 수정 전에 아래 3가지를 먼저 확인한다.
1. **GPU 및 드라이버 버전 확인**:
   ```powershell
   Get-CimInstance Win32_VideoController | Select-Object Name, DriverVersion, AdapterRAM, VideoModeDescription
   ```
2. **TDR(화면 꺼짐/복구) 이벤트 로그 확인**:
   ```powershell
   Get-WinEvent -FilterHashtable @{LogName='System'; Id=4101} -MaxEvents 10 | Format-List TimeCreated, ProviderName, Message
   ```
3. **`pencil-display.exe` 터미널 실행 로그 확인**:
   - `cargo run --release --bin pencil-display -- --usb` (또는 기존 실행 방식)로 실행해 stderr에 `video fallback: ...` 등 어떤 메시지가 출력되는지 기록.

### Step 1 — 기준선(beta.19 DXGI + JPEG) A/B 비교 스위치 추가
0.4 하드웨어 인코더를 끄고 **beta.19 DXGI + 병렬 JPEG 경로**만으로 유선 연결했을 때 화면 꺼짐이 사라지고 지연이 어느 정도인지 먼저 기준선을 측정한다.
- `src/session.rs` 또는 `src/video/native.rs`에 임시/영구 환경 변수(예: `STROKESPAN_DISABLE_HW_VIDEO=1`)를 추가해 H.264/HEVC 오픈을 건너뛰고 바로 `capture_frames`(DXGI + JPEG)로 진입할 수 있게 한다.
- 이 상태에서 USB 연결 시:
  - 화면 꺼짐(TDR) 재발 여부
  - 체감 지연·FPS·CPU 사용률
  을 확인해 `docs/testing/streaming-v05.md`에 기록한다.

### Step 2 — `src/video/windows_mf.cpp` 결함 진단 및 수정
현재 `src/video/windows_mf.cpp`에서 우선 점검해야 할 지점:

1. **오류/진단 가시성 부족 (`ss_open`, L197)**:
   - 현재 `catch(...)`로 모든 `HRESULT`를 삼키고 `nullptr`만 반환해 실패 원인을 알 수 없다.
   - 어떤 단계(`display`, `MFTEnumEx`, `MFT_MESSAGE_SET_D3D_MANAGER`, `SetOutputType`, `ProcessInput`, `ProcessOutput`)에서 무슨 `HRESULT`가 났는지, 어떤 MFT(`MFT_FRIENDLY_NAME_Attribute`)와 GPU 어댑터가 선택됐는지 stderr 로깅을 추가한다.
2. **매 프레임 NV12 텍스처 신규 할당 & GPU 수명/동기화 (`capture()`, L130–151)**:
   - 현재 매 프레임 `CreateTexture2D(NV12)` + `CreateVideoProcessorInputView` + `CreateVideoProcessorOutputView`를 새로 만들고, `VideoProcessorBlt` 직후 `ReleaseFrame()`을 호출한다.
   - `nv12` 텍스처 풀(2~3장 링 버퍼)과 `OutputView`를 재사용하고, MFT가 참조 중인 표면과 겹치지 않는지, `VideoProcessorBlt` 후 `ReleaseFrame()` 및 `ProcessInput` 간 동기화(`context->Flush()` 등)가 안전한지 확인한다.
3. **다중 GPU(내장+외장) 어댑터 불일치 (`open()`, L95–110)**:
   - `display(x, y)`가 모니터가 연결된 어댑터로 `ID3D11Device`를 만들고, `MFTEnumEx`는 다른 GPU의 하드웨어 MFT를 고를 수 있다.
   - `IMFAttributes`의 `MFT_ENUM_HARDWARE_VENDOR_ID_Attribute` 또는 어댑터 LUID 일치 여부를 점검하고, 불일치 시 크로스 어댑터 스톨이나 TDR을 유발하지 않도록 처리한다.
4. **저지연 설정 및 출력 드레인 (`open()` L113, `poll()` L179–195)**:
   - `CODECAPI_AVLowLatencyMode` / `CODECAPI_AVEncMPVDefaultBPictureCount=0`이 실제 선택된 MFT에서 적용됐는지 확인(미지원 시 B-프레임/버퍼링으로 큰 지연 발생).
   - `poll()`의 `for(int i=0; i<16; i++)` 및 `Sleep(1)` 구조에서 출력이 밀리거나 `need`가 쌓이는지 확인.
5. **세션 측 백프레셔 (`src/video/mod.rs`, `src/session.rs`)**:
   - `mpsc::channel(3)`이 가득 찰 때 `waiting = true`로 IDR을 계속 재요청해 루프에 빠지지 않는지 확인.

### Step 3 — 0.5 Windows 가상 드라이버 단계별 시험 (0.4 안정화 이후)
0.4 영상 경로가 안정화된 뒤 진행한다.
1. 시스템 복원 지점 생성, BitLocker 사용 시 복구 키 확인.
2. 관리자 CMD: `bcdedit /set testsigning on` → 재부팅.
3. `StrokeSpan-Test.cer`를 로컬 컴퓨터 `Root` 및 `TrustedPublisher`에 등록.
4. 기능별 단계 설치로 문제 범위 격리:
   - 1단계(유저모드만): `msiexec /i StrokeSpan-Test.msi ADDLOCAL=Core,Display /l*v install-display.log`
   - 2단계(펜 추가): `msiexec /i StrokeSpan-Test.msi ADDLOCAL=Core,Display,Pen /l*v install-pen.log`
   - 3단계(마이크 포함 전체): `msiexec /i StrokeSpan-Test.msi ADDLOCAL=Core,Display,Mic,Pen /l*v install-all.log`
   - MSI 실패 시 `49102107184` 아티팩트의 `Drivers/{Display,Mic,Pen}`으로 `pnputil /add-driver` 개별 시험 가능.
5. 시험 후 원복: `msiexec /x StrokeSpan-Test.msi` → `bcdedit /set testsigning off` → 재부팅.

## 5. 작업·검증 규칙

- 결함은 반드시 **실제 로그·HRESULT·프로파일링 근거**를 확보한 뒤 최소 수정한다.
- 수정 후 같은 커밋에서 아래 3가지를 통과시킨다:
  ```powershell
  cargo fmt --all -- --check
  cargo clippy --locked --workspace --all-targets -- -D warnings
  cargo test --locked --workspace -- --test-threads=1
  ```
- 실측 수치는 `docs/testing/streaming-v05.md`에 기록하고, 검증하지 않은 항목은 미검증으로 남긴다.
- 드라이버는 테스트 서명 개발판으로만 다루며, 정식 서명·일반 배포는 하지 않는다.

## 6. 핵심 파일 지도

| 경로 | 역할 |
|---|---|
| `src/video/windows_mf.cpp` | Windows D3D11 + VideoProcessor + Hardware MFT 인코더 (1순위 조사 대상) |
| `src/video/native.rs` | `ss_open`/`ss_next`/`ss_close` Rust FFI 래퍼 |
| `src/video/mod.rs` | `VID1` 패킷화, `Control::stream` 키프레임/백프레셔/폴백 제어 |
| `src/session.rs` | 세션 시작 시 H.264/HEVC 오픈 및 JPEG(`capture_frames`) 폴백 |
| `src/desktop/dxgi.rs` | beta.19 DXGI 캡처 + 병렬 JPEG 경로 (A/B 비교 기준선) |
| `src/desktop/windows.rs` | Windows 화면 열거, 펜 주입, 브로커 연동 |
| `ipad/PencilDisplay/H264Decoder.swift` | iPad VideoToolbox 디코더 및 IDR 요청/JPEG 복귀 |
| `drivers/broker/broker.cpp`, `devices.h` | 0.5 가상 장치 브로커 서비스 (P1 보강 반영됨) |
| `docs/testing/streaming-v05.md` | 실기기 측정 결과 기록 양식 |
