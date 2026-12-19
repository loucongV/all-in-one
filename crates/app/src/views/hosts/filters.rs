use super::*;
use aio_workbench::ProjectRecord;

#[derive(Default, Clone, PartialEq, Eq)]
pub(super) enum Category {
    #[default]
    All,
    Favorites,
    Recent,
    Offline,
    Group(String),
    Tag(String),
}

pub(super) fn group_label(name: &str) -> &str {
    match name {
        "" => "未分组",
        "未分组" => "未分组（自定义）",
        _ => name,
    }
}

impl Category {
    pub(super) fn name(&self) -> String {
        match self {
            Self::All => "全部主机".into(),
            Self::Favorites => "收藏".into(),
            Self::Recent => "最近使用".into(),
            Self::Offline => "不可达".into(),
            Self::Group(name) => group_label(name).to_owned(),
            Self::Tag(tag) => tag.clone(),
        }
    }

    pub(super) fn title(&self) -> String {
        match self {
            Self::Group(name) if !name.is_empty() => format!("分组 · {name}"),
            Self::Tag(tag) => format!("#{tag}"),
            _ => self.name(),
        }
    }
}

#[derive(Default)]
pub(super) struct HostFilter {
    pub category: Category,
    pub project_id: Option<String>,
}

impl HostFilter {
    pub(super) fn matches_project(&self, host: &Host) -> bool {
        self.project_id
            .as_ref()
            .is_none_or(|id| host.projects.contains(id))
    }

    // 主机列表和左栏各分类的数量都按当前项目筛选，切换分类不改变项目。
    pub(super) fn matches_category(
        &self,
        host: &Host,
        category: &Category,
        offline: impl FnOnce() -> bool,
    ) -> bool {
        if !self.matches_project(host) {
            return false;
        }
        match category {
            Category::All => true,
            Category::Favorites => host.favorite,
            Category::Recent => host.last_connected.is_some(),
            Category::Offline => offline(),
            Category::Group(name) => host.group == *name,
            Category::Tag(tag) => host.tags.contains(tag),
        }
    }

    pub(super) fn new_host(&self) -> Host {
        let mut host = Host {
            auth: Auth::Password,
            projects: self.project_id.iter().cloned().collect(),
            ..Host::default()
        };
        match &self.category {
            Category::Tag(tag) => host.tags.push(tag.clone()),
            Category::Group(name) => host.group = name.clone(),
            _ => {}
        }
        host
    }
}

impl HostsView {
    pub(super) fn project_picker(
        &self,
        projects: Vec<ProjectRecord>,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = cx.entity().downgrade();
        let selected = self.filter.project_id.clone();
        let name = projects
            .iter()
            .find(|p| Some(&p.id) == selected.as_ref())
            .map(|p| format!("项目 {}", p.name))
            .unwrap_or_else(|| "不限项目".into());
        let label = format!("按关联项目筛选 · {name}");
        Button::new("ssh-project-filter")
            .small()
            .ghost()
            .bg(c(if selected.is_some() {
                ACCENT_BLUE_BG
            } else {
                BG_CARD
            }))
            .text_color(c(if selected.is_some() {
                ACCENT_BLUE
            } else {
                TEXT_SECONDARY
            }))
            .accessibility_label(label.clone())
            .tooltip(label)
            .child(
                row()
                    .gap_1()
                    .child(icon(IconName::Link, 13.))
                    .child(
                        div()
                            .truncate()
                            .max_w(px(if narrow { 88. } else { 146. }))
                            .child(name),
                    )
                    .child(icon(IconName::ChevronDown, 12.)),
            )
            .dropdown_menu(move |mut menu, _, _| {
                let options = std::iter::once((None, "不限项目".to_owned())).chain(
                    projects
                        .iter()
                        .map(|p| (Some(p.id.clone()), p.name.clone())),
                );
                for (id, name) in options {
                    let view = view.clone();
                    menu = menu.item(PopupMenuItem::new(name).checked(selected == id).on_click(
                        move |_, _, cx| {
                            let _ = view.update(cx, |this, cx| {
                                this.filter.project_id = id.clone();
                                this.selected = None;
                                cx.notify();
                            });
                        },
                    ));
                }
                menu.min_w(px(184.)).max_h(px(320.)).scrollable(true)
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Category, HostFilter};

    #[test]
    fn a_group_and_a_project_with_the_same_name_are_independent() {
        let mut filter = HostFilter {
            category: Category::Group("ops".into()),
            project_id: None,
        };
        let group_only = filter.new_host();
        assert!(group_only.projects.is_empty());
        filter.project_id = Some("ops".into());
        let mut both = filter.new_host();
        both.projects.push("other".into());
        assert_eq!(both.group, "ops");
        assert!(filter.matches_category(&both, &filter.category, || false));
        assert!(!filter.matches_category(&group_only, &filter.category, || false));

        filter.category = Category::All;
        let project_only = filter.new_host();
        assert!(project_only.group.is_empty());
        assert_eq!(project_only.projects, vec!["ops"]);
        assert!(!filter.matches_category(&project_only, &Category::Group("ops".into()), || false));
        assert!(filter.matches_category(&project_only, &filter.category, || false));
        filter.project_id = Some("other".into());
        assert!(filter.matches_category(&both, &filter.category, || false));
        assert!(!filter.matches_category(&project_only, &filter.category, || false));
    }
}
