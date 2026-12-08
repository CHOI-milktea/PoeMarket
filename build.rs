// 실행 파일에 Windows 매니페스트를 넣는다.
// - 모니터별 DPI 인식, 공용 컨트롤 v6, UTF-8 코드 페이지 (embed-manifest 기본값)
// - `--features admin`이면 관리자 권한 요청 (게임이 관리자 권한이라 배포판은 이게 필요)
use embed_manifest::manifest::ExecutionLevel;
use embed_manifest::{embed_manifest, new_manifest};

fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let mut manifest = new_manifest("PoeMarket");
        if std::env::var_os("CARGO_FEATURE_ADMIN").is_some() {
            manifest = manifest.requested_execution_level(ExecutionLevel::RequireAdministrator);
        }
        embed_manifest(manifest).expect("매니페스트를 넣지 못했습니다");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
