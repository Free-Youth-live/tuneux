//! Windows 应用图标资源构建脚本。

fn main() {
    println!("cargo:rerun-if-changed=../../assets/tuneux-max.ico");
    // embed-resource 是 windows-only 构建依赖：构建脚本按 host 编译，
    // 非 Windows host 不链接该 crate，须以 #[cfg(windows)] 编译期剥离引用；
    // Windows host 段保留，运行时目标判定照旧（交叉编译语义不变）。
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let _ = embed_resource::compile("../../assets/tuneux-max.rc", embed_resource::NONE);
    }
}
