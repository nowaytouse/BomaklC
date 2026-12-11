//! UI copy follows the existing native language preference.

use crate::native_preferences::LanguageChoice;
use crate::native_sources::SourceState;

pub(super) fn collection_label(zh: bool, collection: &str) -> &str {
    match collection {
        "bookmark_html" => {
            if zh {
                "书签 HTML 文件"
            } else {
                "Bookmark HTML file"
            }
        }
        "external_bookmarks" => {
            if zh {
                "外部书签"
            } else {
                "External bookmarks"
            }
        }
        "bookmarks" => {
            if zh {
                "收藏夹"
            } else {
                "Bookmarks"
            }
        }
        "reading_list" => {
            if zh {
                "阅读列表"
            } else {
                "Reading list"
            }
        }
        "source_coverage" => {
            if zh {
                "来源覆盖范围"
            } else {
                "Source coverage"
            }
        }
        "browser_discovery" => {
            if zh {
                "来源发现（未验证）"
            } else {
                "Source discovery (unverified)"
            }
        }
        _ => collection,
    }
}

pub(super) fn source_label(zh: bool, state: SourceState) -> &'static str {
    let (chinese, english) = match state {
        SourceState::Imported => ("已导入", "Imported"),
        SourceState::Empty => ("已读取 · 确认为空", "Read · verified empty"),
        SourceState::Detected => ("已发现 · 尚未读取", "Detected · not read"),
        SourceState::Unsupported => ("当前不支持", "Unsupported"),
        SourceState::Unavailable => ("来源不可用", "Unavailable"),
        SourceState::PermissionDenied => ("权限不足", "Permission denied"),
        SourceState::Failed => ("读取失败", "Failed"),
        SourceState::Unverified => ("未验证", "Unverified"),
        SourceState::Skipped => ("已跳过", "Skipped"),
    };
    if zh {
        chinese
    } else {
        english
    }
}

pub fn tr<'a>(language: LanguageChoice, zh: &'a str, en: &'a str) -> &'a str {
    if language.prefers_chinese() {
        zh
    } else {
        en
    }
}

/// Translate the workspace's fixed labels; unrecognized text stays readable.
pub fn text(language: LanguageChoice, english: &str) -> &str {
    if !language.prefers_chinese() {
        return english;
    }
    match english {
        "Review a copy, keep the original" => "审阅副本，保留原件",
        "◉  Import browsers" => "◉  导入浏览器",
        "▤  Open HTML export" => "▤  打开 HTML 导出文件",
        "◇  Try sample" => "◇  试用示例",
        "⚙  Network settings" => "⚙  网络设置",
        "◐  Toggle appearance" => "◐  切换外观",
        "Bookmark health" => "书签健康检查",
        "Check health" => "开始检测",
        "Refresh check" => "刷新检测",
        "Keep selected" => "保留所选",
        "Exact duplicates" => "精确查重",
        "All bookmarks" => "返回全部书签",
        "Exact duplicate review" => "精确重复审阅",
        "First occurrence" => "首次出现",
        "Batch selection…" => "批量选择…",
        "Hide batch tools" => "收起批量选择",
        "Previous group" => "上一组",
        "Next group" => "下一组",
        "Random copy" => "随机一条",
        "Shortest folder path" => "最短路径",
        "Longest folder path" => "最长路径",
        "From folder…" => "指定文件夹…",
        "Invert selection" => "反选",
        "Keep only the picked copy…" => "每组只留勾选项…",
        "Select confirmed dead" => "选中已确认失效项",
        "Remove selected" => "移除所选",
        "Undo" => "撤销",
        "Export copy…" => "导出副本…",
        "Import bookmarks or try the sample to begin." => "导入书签或试用示例以开始。",
        "Select all bookmarks" => "全选书签",
        "Select duplicate list" => "全选查重列表",
        "Deselect all" => "取消选择",
        "Bookmark selection" => "书签选择列表",
        "Click to pick · drag across rows to select or clear · Shift + arrows for a range" => {
            "逐条点选 · 按住划过可勾选或取消 · Shift＋上下键选择一段"
        }
        "Keep" => "保留",
        "Remove" => "移除",
        "Unreviewed" => "未审阅",
        "Live" => "可访问",
        "Recovered" => "已恢复访问",
        "Confirmed dead" => "已确认失效",
        "Outdated · recheck" => "证据过期 · 需重新检测",
        "Probably dead · review" => "疑似失效 · 需人工复核",
        "Needs review" => "待复核",
        "Protected" => "受访问保护",
        "Temporary failure" => "暂时无法访问",
        "Untested" => "未检测",
        "Recheck" => "需重新检测",
        "◷  Open previous check" => "◷  打开已有检测",
        "Language: cycle" => "切换语言",
        "Choose browser sources" => "选择浏览器来源",
        "Bookmarks" => "收藏夹",
        "Reading list" => "阅读列表",
        "Import selected" => "导入已选来源",
        "Back" => "返回",
        "Looking for browser installations…" => "正在查找可选择的浏览器…",
        "Browser import cancelled; current review is unchanged." => {
            "已取消导入，原审阅内容未改变。"
        }
        "Cancel import" => "取消导入",
        "selected" => "已选中",
        "not selected" => "未选中",
        "Discard review decisions?" => "放弃审阅决定？",
        "Importing another collection discards the current unsaved review decisions." => {
            "导入其他书签集将放弃当前尚未保存的审阅决定。"
        }
        "Bookmarks HTML" => "书签 HTML 文件",
        "Reading bookmarks…" => "正在读取书签…",
        "Reading browser profiles and reading lists…" => "正在读取浏览器配置和阅读列表…",
        "A check is already running; refresh its status." => "已有检测正在运行，请刷新查看状态。",
        "Starting check…" => "正在启动检测…",
        "Check started. Use Refresh check to see progress." => {
            "检测已启动。请使用“刷新检测”查看进度。"
        }
        "Check complete and verified" => "检测已完成并验证",
        "Export reviewed copy?" => "导出审阅后的副本？",
        "Settings were not saved because the existing settings could not be read." => {
            "现有设置无法读取，因此未保存设置。"
        }
        "Settings saved; network changes apply to new checks" => {
            "设置已保存；网络更改会应用于新检测"
        }
        "Route: toggle direct/proxy" => "连接方式：切换直连或代理",
        "Proxy host: toggle" => "代理主机：切换",
        "DNS: cycle provider" => "DNS：切换服务商",
        "DNS fallback: toggle" => "备用 DNS：切换",
        "Scheduling: toggle" => "检测节奏：切换",
        "Proxy port −" => "代理端口 −",
        "Proxy port +" => "代理端口 +",
        "Timeout −" => "超时 −",
        "Timeout +" => "超时 +",
        "Changes apply to new checks." => "更改会应用于新检测。",
        "starting" => "正在启动",
        "running" => "运行中",
        "completed" => "已完成",
        "failed" => "失败",
        "aborted" => "已中止",
        "exited_pending_coverage_verification" => "已退出，等待覆盖范围验证",
        "preparing" => "准备中",
        "site" => "网站检查",
        "content" => "内容检查",
        _ => english,
    }
}

pub fn network_summary(
    lang: LanguageChoice,
    net: crate::native_preferences::NetworkSettings,
) -> String {
    use crate::native_preferences::{DnsStrategy, ScanScheduling};
    let schedule = match net.scheduling {
        ScanScheduling::Conservative => tr(
            lang,
            "保守（最多 2 项同时检测）",
            "Conservative (up to 2 at once)",
        ),
        ScanScheduling::ExtraGentle => {
            tr(lang, "更温和（每次 1 项）", "Extra gentle (one at a time)")
        }
    };
    let route = net
        .proxy_url()
        .unwrap_or_else(|| tr(lang, "直接连接", "Direct connection").to_owned());
    let dns = if net.proxy_url().is_some() {
        tr(
            lang,
            "代理模式不单独查询 DNS",
            "No separate DNS queries in proxy mode",
        )
    } else {
        match net.dns_strategy {
            DnsStrategy::Automatic => tr(lang, "DNS 自动选择", "Automatic DNS"),
            DnsStrategy::CloudflareFirst => "DNS: Cloudflare",
            DnsStrategy::AliDnsFirst => "DNS: AliDNS",
        }
    };
    let backup = if net.proxy_url().is_none() && net.dns_fallback_on_error {
        tr(
            lang,
            "（临时失败时启用备用）",
            " (fallback on temporary failure)",
        )
    } else {
        ""
    };
    format!(
        "{schedule} · {route} · {dns}{backup} · {} {} s",
        tr(lang, "超时", "Timeout"),
        net.timeout_secs
    )
}

pub fn progress(
    language: LanguageChoice,
    state: &str,
    phase: &str,
    completed: u64,
    total: Option<u64>,
) -> String {
    format!(
        "{}: {} · {} · {}/{}",
        tr(language, "检测", "Check"),
        text(language, state),
        text(language, phase),
        completed,
        total.map(|n| n.to_string()).unwrap_or_else(|| "?".into())
    )
}

pub(super) fn file_receipt(zh: bool, rows: &[crate::native_sources::SourceRow]) -> Option<String> {
    let (files, items) = rows
        .iter()
        .filter(|r| {
            r.collection == "bookmark_html"
                && matches!(r.state, SourceState::Imported | SourceState::Empty)
        })
        .filter_map(|r| r.count)
        .fold((0usize, 0u128), |(files, items), n| {
            (files + 1, items + n as u128)
        });
    (files > 0).then(|| {
        if zh {
            format!("已读取 {files} 个书签文件，共 {items} 条书签")
        } else {
            format!("Read {files} bookmark files · {items} bookmarks")
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_progress_and_unknown_values_follow_existing_preference() {
        assert_eq!(
            text(LanguageChoice::SimplifiedChinese, "Keep selected"),
            "保留所选"
        );
        assert_eq!(
            text(LanguageChoice::English, "Keep selected"),
            "Keep selected"
        );
        assert_eq!(
            text(LanguageChoice::SimplifiedChinese, "custom browser"),
            "custom browser"
        );
        assert_eq!(
            progress(
                LanguageChoice::SimplifiedChinese,
                "running",
                "content",
                3,
                Some(8)
            ),
            "检测: 运行中 · 内容检查 · 3/8"
        );
        assert_eq!(
            progress(LanguageChoice::English, "running", "content", 3, None),
            "Check: running · content · 3/?"
        );
        assert_eq!(
            tr(LanguageChoice::System, "中", "en"),
            if LanguageChoice::System.prefers_chinese() {
                "中"
            } else {
                "en"
            }
        );
    }
}
