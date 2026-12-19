use aio_platform::ssh::{Auth, Host};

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

    pub(super) fn matches(&self, host: &Host, offline: impl FnOnce() -> bool) -> bool {
        match self {
            Self::All => true,
            Self::Favorites => host.favorite,
            Self::Recent => host.last_connected.is_some(),
            Self::Offline => offline(),
            Self::Group(name) => host.group == *name,
            Self::Tag(tag) => host.tags.contains(tag),
        }
    }

    pub(super) fn new_host(&self) -> Host {
        let mut host = Host {
            auth: Auth::Password,
            ..Host::default()
        };
        match self {
            Self::Tag(tag) => host.tags.push(tag.clone()),
            Self::Group(name) => host.group = name.clone(),
            _ => {}
        }
        host
    }
}

#[cfg(test)]
mod tests {
    use super::Category;

    #[test]
    fn creating_a_host_inherits_only_the_selected_group_or_tag() {
        let group = Category::Group("ops".into());
        let tag = Category::Tag("ops".into());
        let grouped = group.new_host();
        let tagged = tag.new_host();
        assert_eq!(grouped.group, "ops");
        assert!(grouped.tags.is_empty());
        assert_eq!(tagged.tags, ["ops"]);
        assert!(tagged.group.is_empty());
        assert!(group.matches(&grouped, || false));
        assert!(!group.matches(&tagged, || false));
        assert!(tag.matches(&tagged, || false));
        assert!(!tag.matches(&grouped, || false));
        assert!(Category::Group(String::new()).matches(&tagged, || false));
    }
}
