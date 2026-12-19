use super::*;
use anyhow::{Result, ensure};

pub(super) enum GroupDialog {
    Edit {
        original: Option<String>,
        name: Entity<InputState>,
    },
    Dissolve(String),
}

pub(super) fn validate_name(name: &str) -> Result<()> {
    ensure!(!name.trim().is_empty(), "请填写分组名称");
    ensure!(
        name != "未分组",
        "「未分组」用于没有分组的主机，请换一个名称"
    );
    ensure!(!name.contains(char::is_control), "分组名称不能包含控制字符");
    Ok(())
}

fn save_group_name(
    groups: &mut BTreeSet<String>,
    hosts: &mut [Host],
    original: Option<&str>,
    name: &str,
) -> Result<()> {
    validate_name(name)?;
    ensure!(
        original == Some(name) || !groups.contains(name),
        "同名分组已存在"
    );
    if let Some(original) = original {
        replace_group(groups, hosts, original, name)?;
    }
    groups.insert(name.to_owned());
    Ok(())
}

fn replace_group(
    groups: &mut BTreeSet<String>,
    hosts: &mut [Host],
    original: &str,
    replacement: &str,
) -> Result<()> {
    ensure!(groups.remove(original), "分组已不存在");
    for host in hosts.iter_mut().filter(|h| h.group == original) {
        host.group = replacement.to_owned();
    }
    Ok(())
}

impl HostsView {
    pub(super) fn edit_group(
        &mut self,
        original: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder("例如 生产环境、测试环境")
                .default_value(original.clone().unwrap_or_default())
        });
        self.error = None;
        self.dialog = Some(Dialog::Group(GroupDialog::Edit { original, name }));
        cx.on_next_frame(w, |this, w, cx| {
            if let Some(Dialog::Group(GroupDialog::Edit { name, .. })) = &this.dialog {
                name.update(cx, |input, cx| input.focus(w, cx));
            }
        });
        cx.notify();
    }

    pub(super) fn save_group(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Group(dialog)) = &self.dialog else {
            return;
        };
        let mut groups = self.groups.clone();
        let mut hosts = self.hosts.clone();
        let (change, category) = match dialog {
            GroupDialog::Edit { original, name } => {
                let name = name.read(cx).value().trim().to_owned();
                (
                    save_group_name(&mut groups, &mut hosts, original.as_deref(), &name),
                    Category::Group(name),
                )
            }
            GroupDialog::Dissolve(original) => (
                replace_group(&mut groups, &mut hosts, original, ""),
                Category::Group(String::new()),
            ),
        };
        if let Err(err) = change {
            self.error = Some(err.to_string());
        } else if self.persist_library(hosts, groups) {
            self.filter.category = category;
            self.selected = None;
            self.dismiss(cx);
        }
        cx.notify();
    }

    pub(super) fn group_menu(&self, name: String, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        tool("group-actions", IconName::Ellipsis, "管理分组")
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let rename_view = view.clone();
                let rename_group = name.clone();
                let dissolve_view = view.clone();
                let dissolve_group = name.clone();
                menu.item(PopupMenuItem::new("重命名分组…").on_click(move |_, w, cx| {
                    let _ = rename_view.update(cx, |this, cx| {
                        this.edit_group(Some(rename_group.clone()), w, cx)
                    });
                }))
                .item(PopupMenuItem::new("解散分组…").on_click(move |_, _, cx| {
                    let _ = dissolve_view.update(cx, |this, cx| {
                        this.dialog =
                            Some(Dialog::Group(GroupDialog::Dissolve(dissolve_group.clone())));
                        this.error = None;
                        cx.notify();
                    });
                }))
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{BTreeSet, Host, replace_group, save_group_name};

    #[test]
    fn renaming_and_dissolving_a_group_preserves_every_project_link() {
        let mut groups = BTreeSet::from(["ops".into(), "dev".into()]);
        let host = Host {
            group: "ops".into(),
            projects: vec!["ops".into(), "shared".into()],
            ..Host::default()
        };
        let mut hosts = vec![
            host.clone(),
            Host {
                group: "dev".into(),
                ..Host::default()
            },
        ];
        let before = hosts.clone();
        for invalid in ["", "未分组", "dev", "ops\n"] {
            assert!(save_group_name(&mut groups, &mut hosts, Some("ops"), invalid).is_err());
            assert_eq!(hosts, before);
            assert!(groups.contains("ops"));
        }
        save_group_name(&mut groups, &mut hosts, Some("ops"), "release").unwrap();
        assert_eq!(hosts[0].group, "release");
        assert_eq!(hosts[0].projects, host.projects);
        replace_group(&mut groups, &mut hosts, "release", "").unwrap();
        assert_eq!(
            hosts[0],
            Host {
                group: String::new(),
                ..host
            }
        );
        assert_eq!(hosts[1], before[1]);
        assert_eq!(groups, BTreeSet::from(["dev".into()]));
    }
}
