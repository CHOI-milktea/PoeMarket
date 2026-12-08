# PoeMarket

### [⬇ 최신 버전 내려받기 (PoeMarket.exe)](https://github.com/CHOI-milktea/PoeMarket/releases/latest/download/PoeMarket.exe)

받은 파일을 전용 폴더에 넣고 실행하면 됩니다 (옆에 설정·캐시 파일이 생깁니다 — [설치와 실행](#설치와-실행)).
바뀐 점과 이전 버전은 [릴리스 목록](https://github.com/CHOI-milktea/PoeMarket/releases)에 있습니다.

> **이 프로젝트는 Grinding Gear Games와 무관하며, Grinding Gear Games의 승인이나 보증을 받지 않았습니다.**
> Path of Exile과 관련 이름·그림의 권리는 Grinding Gear Games에 있습니다. 이 저장소에는 화면 사진과
> 아이템 문구를 읽는 데 필요한 몇몇 낱말(`아이템 종류:` 등) 말고는 게임 데이터(그림·이름 목록 등)가 들어 있지 않으며,
> 프로그램이 실행될 때 사용자 PC에 설치된 게임 파일에서 읽기만 합니다.
>
> *This product isn't affiliated with or endorsed by Grinding Gear Games in any way.*

Path of Exile 1·2 **한글 클라이언트**용 시세 확인 오버레이입니다. 게임 중 아이템에 커서를 올리고
마우스 뒤로 버튼을 누르면 커서 옆에 시세가 뜹니다.

## 만든 목적

게임 옆에 늘 켜 두는 프로그램이라 **작고, 가볍고, 빠르게** 만드는 것과 **키보드 없이** 쓰는 것을 목표로 했습니다.

- **작고 가볍게** — 실행 파일 하나(약 2MB)이고 설치나 런타임이 필요 없습니다. 게임이 꺼져 있을 때는
  알림 영역에서 쉬기만 합니다 (CPU 0, 메모리 몇 MB).
- **빠르게** — 버튼을 누르면 바로 창이 뜨도록, 시세와 게임 데이터는 미리 준비해 두고 창은 직접 그립니다.
- **키보드 없이** — 조회, 검색 조건 고르기, 글자 크기, 리그 바꾸기를 모두 마우스(뒤로 버튼·휠)로 합니다.
  게임 단축키와 겹치지 않고, 한 손은 계속 키보드 위에서 게임을 할 수 있습니다.

## 할 수 있는 것

- **화폐·조각류** — 인게임 화폐 교환소의 시간별 시세를 바로 보여 줍니다. [◀ 이전 시간] / [다음 시간 ▶]로
  지난 시간의 시세도 볼 수 있습니다. 교환소에 없는 품목은 poe.ninja 시세를 씁니다.

  ![시세 창 — POE1 신성한 오브, POE2 엑잘티드 오브](docs/images/price.png)

- **장비 등** — 검색 옵션 창에서 검색 범위·옵션·값 조건을 골라 [검색]하면 거래소 매물을 가져와
  인게임 시세로 환산해 싼 순서로 다시 정렬합니다. [브라우저에서 열기]로 같은 검색을 거래소 웹에서 열 수 있습니다.
  - 값 조건은 줄에 적힌 숫자 기준입니다: 화살표를 누르면 ↑ 이 값 이상, ↓ 이 값 이하, – 값 없이 (옵션이 붙어 있기만 하면).
    옵션마다 좋은 쪽이 기본값이고, 바꾸면 기억합니다.
  - 기준값은 그 옵션 계층의 최소값입니다(같은 계층 이상). 스킬 레벨·최대 저항처럼 1 차이가 큰 옵션
    (계층 범위 폭 2 이하, 값 10 이하)과 고유 아이템은 지금 수치를 기준으로 합니다.
  - 숫자를 누르면 같은 계층 최소값(파란 회색) ↔ 지금 수치(금색)로 바뀌고, 옵션마다 기억합니다.
    지금 방향에서 두 값이 같으면 눌러도 바뀌지 않습니다 — +46(46-48)은 ↑에선 둘 다 46이지만 ↓에선 48 / 46으로 바뀝니다.
    고유 아이템은 늘 지금 수치로 검색합니다 (금색).

  ![검색 옵션 창(옵션 체크) · 검색 결과](docs/images/search.png)

  <sub>사진의 매물 목록은 화면 시험용 예시 데이터입니다.</sub>

- **리그 바꾸기** — 고른 리그의 시세를 다시 받습니다.

  ![리그 창](docs/images/league.png)

- **글자 크기** (0.7~2배)
- 한글 이름·옵션 문구·품목 그림은 게임 클라이언트 파일에서 읽어 씁니다 (게임 패치 때만 다시 읽음).

## 설치와 실행

1. [최신 `PoeMarket.exe`](https://github.com/CHOI-milktea/PoeMarket/releases/latest/download/PoeMarket.exe)를 받아
   **전용 폴더를 하나 만들어** 넣습니다 (예: `문서\PoeMarket`). 실행하면 exe 옆에 설정(`config.json`)·
   시세 캐시(`*.json`)·품목 그림(`icons` 폴더)·로그가 생기므로, 바탕 화면이나 다운로드 폴더에 그냥 두면 지저분해집니다.
   - 바탕 화면에서 켜고 싶으면 exe를 오른쪽 클릭 → (Windows 11은 **더 많은 옵션 표시**) →
     **보내기** → **바탕 화면에 바로 가기 만들기**로 바로 가기를 만들어 쓰세요.
2. 실행하면 관리자 권한을 요청합니다. 게임이 관리자 권한으로 돌기 때문에, 일반 권한 프로그램은
   게임 창에 Ctrl+C를 보내거나 마우스 버튼을 받을 수 없습니다.
3. 알림 영역(작업 표시줄 오른쪽)에 아이콘이 생기면 준비된 것입니다. 게임을 켜면 시세 데이터를
   준비합니다 (처음 한 번은 조금 걸립니다).

**처음 받을 때·켤 때 경고가 뜰 수 있습니다.** 개인이 만든 인증서(자체 서명)로 서명했고, 관리자 권한·마우스 후크를
쓰기 때문입니다. 이 저장소의 [릴리스](https://github.com/CHOI-milktea/PoeMarket/releases)에서 받은 파일이면 다음처럼 넘어가면 됩니다.

- 브라우저가 "흔히 다운로드되지 않는 파일"이라고 하면 → **유지**(또는 **계속**)
- **Windows의 PC 보호** 파란 창이 뜨면 → **추가 정보** → **실행**
- 관리자 권한 창(UAC)에 게시자가 **알 수 없음**으로 나오는 것도 같은 이유입니다 → **예**
- 백신이 막으면 그 백신의 예외 목록에 `PoeMarket.exe`를 넣어 주세요. 소스는 모두 이 저장소에 있습니다.

## 사용법

| 조작 | 하는 일 |
|---|---|
| 아이템에 커서 + **마우스 뒤로 버튼** | 시세 창 (화폐류) / 검색 옵션 창 (그 외) |
| 뒤로 버튼 누른 채 **휠** | 글자 크기 |
| 뒤로 버튼 누른 채 **휠 클릭** | 리그 바꾸기 |
| 커서를 창 밖으로 | 창 닫기 |
| 알림 영역 아이콘 **더블클릭** | 로그 보기 |
| 알림 영역 아이콘 **오른쪽 클릭** | 메뉴 (상태, 로그, 설정 파일, 프로그램 폴더, 업데이트 확인, 라이선스 정보, 종료) |

## 설정 (`config.json`)

프로그램 폴더의 `config.json`입니다. 없으면 기본값으로 실행하고, 리그·글자 크기를 바꾸면 그때 씁니다.

| 키 | 기본값 | 뜻 |
|---|---|---|
| `mouse_button` | `"mouse4"` | 조회 버튼. `mouse4` = 뒤로 버튼, `mouse5` = 앞으로 버튼 |
| `exit_with_game` | `false` | 게임을 끄면 같이 종료 |
| `startup_notification` | `true` | 켤 때 알림 풍선 |
| `update_check` | `true` | 켤 때 새 버전 확인 (GitHub 접속). `false`면 알림 영역 메뉴로 누를 때만. 켤 때 묻는 창에서 **아니요**를 누르면 `false`가 됩니다 |
| `font_scale` | `1.0` | 글자 크기 (휠로 바꾸면 여기 남음) |
| `result_count` | `10` | 검색 결과에 보여 줄 매물 수 |
| `search_status` | `"securable"` | 거래소 매물 조건: `securable` 즉시 구입 / `online` 직접 거래 / `available` 둘 다 / `any` 전체 |
| `rank_by_ingame_rate` | `true` | 매물 가격을 인게임 시세로 환산해 다시 정렬 |
| `price_pool` | `10` | 다시 정렬할 때 받아 볼 매물 수 |
| `league_poe1`, `league_poe2` | (자동) | 리그 창에서 고른 리그 |

## 업데이트

켤 때(그리고 알림 영역 메뉴의 **업데이트 확인**으로) 이 저장소의 최신 릴리스를 확인합니다
(켤 때 확인은 설정 `update_check`로 끌 수 있고, 켤 때 묻는 창에서 **아니요**를 눌러도 꺼집니다.
다시 켜려면 `config.json`의 `update_check`를 `true`로). 새 버전이면
예/아니요로 묻고, 예를 누르면 새 `PoeMarket.exe`를 받아 **서명을 확인한 뒤** 바꾸고 다시 켭니다.
서명한 뒤로 파일이 바뀌지 않았고 서명자가 배포 인증서일 때만 설치하므로, 저장소 계정을 도둑맞아도
개인키 없이는 가짜 업데이트를 넣을 수 없습니다. 설정·시세 데이터·그림은 그대로 둡니다.

## 개발

### 준비

[rustup](https://rustup.rs)으로 Rust(stable, `x86_64-pc-windows-msvc`)를 설치합니다.
실행 파일에 VC++ 런타임을 넣어 빌드하므로(`crt-static`) 받는 사람 PC에 재배포 패키지가 없어도 됩니다.

### 빌드

| 방법 | 내용 |
|---|---|
| `run.bat` | 빠른 빌드(`fast` 프로필, 몇 초) → `dist\PoeMarket`에 복사 → 실행. 시험용 |
| `build.bat` | 배포 빌드: 백업 → 테스트(실패하면 멈춤) → 관리자 권한 빌드 → `dist\PoeMarket` → 서명 |
| `cargo build --profile fast` | 직접 빌드 (관리자 권한 요청 없음 — 바로 실행해 시험) |
| `cargo build --release --features admin` | 배포판과 같은 빌드 (UAC 요청) |
| `cargo test --profile fast` | 테스트 |

- 빌드 산출물(수백 MB~GB)은 저장소 안 `target\`에 생깁니다 (git에 올라가지 않음). cargo를 직접 불러도
  같은 곳이고, `build.bat`·`run.bat`도 그 자리를 씁니다.
- 서명은 [sign.ps1](sign.ps1)이 합니다. 인증서는 [src/update.rs](src/update.rs)의 `SIGNER` 지문으로 찾으므로
  빌드가 서명하는 인증서와 업데이트가 확인하는 인증서가 늘 같습니다. 개인키는 Windows 인증서 저장소에만 있고
  저장소에는 들어가지 않습니다. 그 인증서가 없는 PC에서는 서명 없이 빌드되며, 실행은 되지만 업데이트로 배포할 수는 없습니다.
- `--ignored` 테스트는 실제 데이터·화면이 필요한 확인용입니다. 예: 화면은
  `SCREEN_SHOT_DIR=<폴더> cargo test --profile fast ui_real -- --ignored` (통신 없이 실제 흐름으로 창을 띄워 찍음).

### 새 버전 내기

1. `Cargo.toml`의 `version`을 올립니다 (예: `0.1.0` → `0.1.1`).
2. `build.bat` → 서명된 `dist\PoeMarket\PoeMarket.exe`.
   의존성이 바뀌었으면 `THIRD-PARTY-NOTICES.txt`도 새로 쓰이니 함께 커밋합니다.
3. 소스를 커밋·푸시합니다.
4. 바뀐 점을 `release-notes.txt`(UTF-8, git에 올라가지 않음)에 적고 `release.bat`을 실행합니다.
   업데이트를 묻는 창에 앞 12줄이 보입니다. 안쪽 일은 [release.ps1](release.ps1)이 합니다.

   태그 `v<버전>`으로 릴리스를 만들고 `dist\PoeMarket\PoeMarket.exe`를 붙입니다. 그 전에 exe가 `SIGNER`로
   서명됐는지, exe에 들어가는 소스가 커밋·푸시됐는지(README 같은 건 상관없음), 같은 태그가 이미 있는지 확인합니다. 로그인은 git 푸시가 쓰는 GitHub
   로그인을 그대로 빌려 씁니다. 웹에서 직접 올려도 되지만, 업데이트와 README의 다운로드 링크가 `PoeMarket.exe`라는
   이름으로 찾으므로 파일 이름을 바꾸면 안 됩니다.

서명 인증서를 바꾸면 [src/update.rs](src/update.rs)의 `SIGNER`도 바꿔야 하고, 그 전 버전들은 새 인증서
빌드를 받지 않습니다 (한 번은 손으로 교체).

### 구조

숨은 창 하나와 메시지 루프 하나(메인 스레드)가 트레이 클릭·게임 켜짐(셸 훅)·게임 종료·마우스 조합을
모두 받습니다. 이벤트가 없으면 메인 스레드는 잠들어 있고, 통신·검색 같은 무거운 일은 작업 스레드가
하고 결과를 `PostMessage`로 보냅니다.

| 파일 | 내용 |
|---|---|
| [main.rs](src/main.rs) | 시작, 창 프로시저, 조회 흐름 |
| [watcher.rs](src/watcher.rs) | 게임 켜짐·꺼짐 감지 |
| [mouse.rs](src/mouse.rs) | 저수준 마우스 후크 (뒤로 버튼 + 휠 조합) |
| [clip.rs](src/clip.rs) | 게임에 Ctrl+C 보내기, 클립보드 읽기·복원 |
| [item.rs](src/item.rs) | 아이템 문구 파서·DPS ([테스트](src/item/tests.rs)) |
| [labels.rs](src/labels.rs) | 파서가 찾는 클립보드 문구 |
| [client.rs](src/client.rs) | 게임 클라이언트(Content.ggpk)에서 한글 이름·문구 읽기 |
| [statdesc.rs](src/statdesc.rs) | 게임 옵션 문구 틀로 옵션 줄을 거래소 옵션에 잇기 |
| [icons.rs](src/icons.rs) | 품목 그림 |
| [engine.rs](src/engine.rs) | 데이터 준비 스레드, 조회 응답 |
| [exchange.rs](src/exchange.rs) | 인게임 화폐 교환소 시세, poe.ninja |
| [search.rs](src/search.rs) | 거래소 검색: 옵션·범위·쿼리, 매물 조회, 다시 정렬 |
| [defs.rs](src/defs.rs) | 거래소 정의 데이터 |
| [optdirs.rs](src/optdirs.rs) | 옵션 값 방향(이상/이하) 기본값·기억 |
| [overlay.rs](src/overlay.rs) | 오버레이 창 (직접 그리기, 배치·닫기 규칙) |
| [dwtext.rs](src/dwtext.rs) | DirectWrite 글자 그리기 |
| [tray.rs](src/tray.rs) | 알림 영역 아이콘·알림·메뉴 |
| [update.rs](src/update.rs) | 업데이트 확인·서명 확인·교체 |
| [net.rs](src/net.rs) | HTTPS(Windows 내장 TLS), 거래소 요청 제한 지키기 |
| [cache.rs](src/cache.rs) | 디스크 캐시 |
| [config.rs](src/config.rs) | config.json |
| [util.rs](src/util.rs) | 문자열 변환, 로그, 메모리 측정 |

## 라이선스

[MIT](LICENSE). 실행 파일에 함께 들어가는 오픈소스 라이브러리(Rust 크레이트)의 라이선스는
[THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt)에 모았습니다 (`notices.ps1`이 의존성에서 만들며,
`build.bat`이 빌드할 때마다 새로 씁니다). 모두 MIT·Apache-2.0·Zlib·Unicode-3.0 같은 허용형 라이선스입니다.
두 파일은 실행 파일 안에도 들어 있어 알림 영역 메뉴의 **라이선스 정보**로 볼 수 있습니다
(exe만 배포하거나 업데이트로 exe만 바뀌어도 고지가 함께 갑니다).
