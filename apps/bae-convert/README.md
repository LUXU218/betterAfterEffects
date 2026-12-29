# bae-convert · BAE ↔ AEP 双向工程转换器

独立的 **BetterEffects (BAE)** 与 **Adobe After Effects (AE)** 工程双向转换工具，内置**原生桌面图形界面**与**命令行批量处理**两种模式。

专门解决团队协作中「用 BAE 做了工程却回不去 AE / 低版本 AE 打不开 / `.baez` 打包工程转回 AE 丢素材」等交接痛点。

## 核心能力

- **BAE → AE 原生工程（`.aep`）**：直接写出 After Effects 原生二进制工程（双击即可打开），支持选择目标版本：
  - `AE 2026 (26.x)` / `AE 2025 (25.x)` / `AE 2024 (24.x)` / `AE 2023 (23.x)`
  - `AE 2022 (22.x)` / `AE 2021 (18.x)` / `AE 2020 (17.x)`
- **BAE → AE 全版本重建脚本（`.jsx`）**：针对更早的 **AE CC 2018 / 2019** 或脚本批处理场景，生成单文件自包含 ExtendScript 脚本，在任意版本 AE 中通过 `文件 ▸ 脚本 ▸ 运行脚本文件...` 即可一步撤销重建工程。
- **`.baez` 内嵌素材与字体自动解包并重连**：将带素材的 `.baez`（或内嵌素材的 `.bae`）转为 `.aep` / `.jsx` 时，自动解包素材至 `<工程名>_assets/`、解包字体至 `<工程名>_fonts/`，并自动重写工程内素材路径指向解包后的磁盘位置，避免 AE 打开变成离线彩条。
- **跨机外部素材路径自动修正**：转换前自动通过相对路径与路径映射定位本机存在的素材，修复另一台电脑留下的失效绝对路径。
- **AE → BAE 反向转换**：支持 `.aep`（AE 15.0 – 26.x）、`.mogrt` 动态图形模板、`.bae-interchange.json` 转为单文件 `.bae` 或自包含 `.baez` 包。
- **只读兼容性预检（`inspect`）**：转换前先扫描合成、图层、素材、字体与目标 AE 版本兼容性，明确列出无法直接写入或降级后会被移除/替换的具体位置。
- **默认宽容 + 可选严格模式**：默认自动跳过极少数目标版本不支持的项并完整报告，保证转出的 `.aep` 能被 AE 正常打开；需要零遗漏校验时可开启 `--strict`。

## 构建方式

在仓库根目录执行：

```powershell
cargo build --release -p bae-convert
```

产物位于 `target/release/bae-convert.exe`（Windows）或 `target/release/bae-convert`（macOS）。

## 图形界面用法

直接双击 `bae-convert.exe`，或无参数运行：

```powershell
bae-convert
```

1. 将 `.bae` / `.baez` / `.aep` / `.mogrt` 文件或整个文件夹直接拖入窗口（或点击「+ 添加工程」「+ 文件夹」）。
2. 选择转换目标（`.aep` 并选定 AE 2026–2020 版本，更早的 CC 2018 / 2019 选择 `.jsx` 脚本，或反向转 `.bae` / `.baez`）。
3. 可先点「兼容性预检」查看兼容详情，再点「开始转换」。
4. 转换完成后在右侧查看中文报告，点击「打开输出位置」直达生成文件。

## 命令行用法

```powershell
# 快捷转换（.bae/.baez 默认转 AE 26.x .aep；.aep 默认转 .bae）
bae-convert Film.bae

# 转为指定旧版 AE 工程（25 / 24 / 23 / 22 / 21 / 20）
bae-convert convert Film.baez --ae 22 -o D:\deliver\Film_22.aep

# 转为全版本 AE 脚本（兼容 AE CC 2018 – 2026）
bae-convert convert Film.bae --to jsx -o D:\deliver\Film.jsx

# 批量转换整个文件夹里的工程到指定目录，并生成中文报告
bae-convert convert D:\projects_bae --to aep --ae 25 -o D:\projects_aep --write-report

# 将 AE 工程 / .mogrt 转为 BAE 单文件或自包含 .baez
bae-convert convert Shot.aep --to bae
bae-convert convert Shot.aep --to baez --used-only --embed-fonts

# 转换前只读预检（支持 --json 输出给自动化脚本）
bae-convert inspect Film.bae --ae 23
bae-convert inspect Film.bae --ae 23 --json
```
