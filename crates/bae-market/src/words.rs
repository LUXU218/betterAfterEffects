//! The Chinese.

pub(crate) const ZH: &[(&str, &str)] = &[
    // What goes wrong.
    (
        "This is not a BAE plug-in: there is no bae-plugin.toml in it.",
        "这不是 BAE 插件：里面没有 bae-plugin.toml。",
    ),
    ("The file cannot be read: {what}", "这个文件读不了：{what}"),
    (
        "Not installed: “{what}” in it is a kind of file no plug-in may have.",
        "没有安装：里面的“{what}”不是插件可以带的文件。",
    ),
    (
        "Not installed: not every system can have a file named “{what}”.",
        "没有安装：文件名“{what}”在有的系统上不能用。",
    ),
    (
        "Not installed: it is larger than a plug-in may be.",
        "没有安装：超过了插件的大小上限。",
    ),
    (
        "Not installed: the plug-in does not load. For its author: {what}",
        "没有安装：这个插件加载不了。给作者看的原因：{what}",
    ),
    (
        "Not installed: it is for BAE {what}.",
        "没有安装：它要 BAE {what}。",
    ),
    (" This is {what}.", "这里是 {what}。"),
    (
        "Not installed: it is only for {what}.",
        "没有安装：它只能在 {what} 上用。",
    ),
    (
        "Not installed: “{what}” is an id of BAE's own.",
        "没有安装：“{what}”是 BAE 自己用的编号。",
    ),
    (
        "Not installed: it is a program of its own (native code), and BAE installs none yet.",
        "没有安装：它带自己的程序（原生代码），BAE 现在还不装这一类。",
    ),
    (
        "Not installed: it carries code, so you have to approve it first.",
        "没有安装：它带代码，要你先同意。",
    ),
    ("“{what}” is not installed.", "没有安装“{what}”。"),
    (
        "Somebody put this plug-in there by hand, BAE does not delete it: {what}",
        "这个插件是手动放进去的，BAE 不会替你删：{what}",
    ),
    (
        "The plug-in market has no “{what}” for this BAE.",
        "插件市场里没有适合这个 BAE 的“{what}”。",
    ),
    (
        "The list of the plug-in market is not the real one. It was not used.",
        "插件市场的目录不是真的，没有使用。",
    ),
    (
        "The list of the plug-in market cannot be read: {what}",
        "插件市场的目录读不了：{what}",
    ),
    (
        "The plug-in market needs a newer BAE. Update BAE first.",
        "插件市场需要新一点的 BAE，请先更新 BAE。",
    ),
    (
        "Not installed: what was downloaded is not what the plug-in market has. It was deleted.",
        "没有安装：下载到的和插件市场里的不是同一个文件，已经删掉。",
    ),
    (
        "For the plug-in market the package still needs: {what}",
        "要放进插件市场，这个包还缺：{what}",
    ),
    ("The download was stopped.", "已停止下载。"),
    (
        "The plug-in market does not answer. {what}",
        "连不上插件市场。{what}",
    ),
    (
        "The file is not there any more. Look again later.",
        "这个文件已经不在了，过一会儿再来看。",
    ),
    (
        "Another BAE is installing something. Try again in a moment.",
        "另一个 BAE 正在安装，过一会儿再试。",
    ),
    ("There is not enough disk space.", "磁盘空间不够。"),
    (
        "BAE may not write into this folder: {what}",
        "BAE 没有权限写进这个文件夹：{what}",
    ),
    ("It did not work: {what}", "没有成功：{what}"),
    // What a plug-in could do.
    ("See nothing of your project", "看不到你的工程"),
    ("Read the open project", "读取打开的工程"),
    (
        "Read and change the open project (Undo takes it back)",
        "读取和修改打开的工程（可以撤销）",
    ),
    (
        "Read the files in the project's folder",
        "读取工程文件夹里的文件",
    ),
    (
        "Write files into the project's folder",
        "往工程文件夹里写文件",
    ),
    ("Read the footage of the project", "读取工程用到的素材"),
    ("Read files you choose for it", "读取你为它选的文件"),
    ("Write files where you choose", "把文件写到你选的位置"),
    (
        "Read every file on this computer",
        "读取这台电脑上的任何文件",
    ),
    (
        "Write and delete files anywhere on this computer",
        "在这台电脑的任何位置写入和删除文件",
    ),
    (
        "Connect to {what} and send data there",
        "连接 {what}，并往那里发送数据",
    ),
    ("Read the clipboard", "读取剪贴板"),
    ("Put something on the clipboard", "往剪贴板里放东西"),
    ("Read and change the clipboard", "读取和修改剪贴板"),
    ("Render frames of the project", "渲染工程里的画面"),
    (
        "Start other programs on this computer: they can do everything you can",
        "启动这台电脑上的其他程序：你能做的它们都能做",
    ),
    (
        "Use the graphics card directly, past BAE",
        "绕过 BAE 直接使用显卡",
    ),
    // `bae plugin`.
    (
        "{name} {version} is installed.",
        "已安装 {name} {version}。",
    ),
    (
        "{name} {version} was installed already.",
        "{name} {version} 本来就装着。",
    ),
    (
        "{name} is {version} now, it was {before}.",
        "{name} 已从 {before} 换成 {version}。",
    ),
    (
        "BAE loads it when it starts. One that is open finds it with Preferences > Plug-in & Script Folders > Search Again.",
        "BAE 启动时会加载它。BAE 已经开着的，在“首选项 > 插件和脚本文件夹”里点“重新查找”。",
    ),
    (
        "It is a program of its own and can do everything you can. It says that it will:",
        "它是独立的程序，你能做的它都能做。它自己说会：",
    ),
    ("It carries a script, which could:", "它带有脚本，能够："),
    ("To install it, approve that:", "同意的话，用这条命令安装："),
    (
        "{name} is removed. Projects that use it keep what they have of it.",
        "已卸载 {name}。用到它的工程不受影响，参数都还在。",
    ),
    (
        "{id} is loaded again from the next start on.",
        "从下次启动起，重新加载 {id}。",
    ),
    (
        "{id} stays installed and is not loaded from the next start on.",
        "{id} 还装着，从下次启动起不再加载。",
    ),
    (
        "{name} was withdrawn and is not loaded any more: {why}",
        "{name} 已被撤下，不再加载：{why}",
    ),
    ("This is the list of {date}.", "这是 {date} 的目录。"),
    (" (installed: {version})", "（已装 {version}）"),
    ("Nothing was found.", "没有找到。"),
    (
        "{name}: {version} is there, installed is {before}.",
        "{name}：有 {version}，现在装的是 {before}。",
    ),
    ("Everything is up to date.", "都是最新的。"),
    (
        "{name} {version} is listed in {file}",
        "{name} {version} 已写进 {file}",
    ),
    ("By", "作者："),
    ("It is disabled.", "它已停用。"),
    (
        "Its files were changed after it was installed.",
        "安装以后它的文件被改动过。",
    ),
    ("It carries no code.", "它不带代码。"),
];
