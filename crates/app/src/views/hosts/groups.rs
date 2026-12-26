use super::*;
use anyhow::{Result, ensure};

/// A search can temporarily reveal matching groups without changing the library view.
#[derive(Default)]
pub(super) struct GroupExpansion {
    collapsed: HashSet<String>,
    search: Option<HashSet<String>>,
}

impl GroupExpansion {
    pub fn search_changed(&mut self, searching: bool) {
        self.search = searching.then(HashSet::new);
    }

    pub fn is_collapsed(&self, name: &str) -> bool {
        self.search
            .as_ref()
            .unwrap_or(&self.collapsed)
            .contains(name)
    }

    pub fn toggle(&mut self, name: &str) {
        let collapsed = self.search.as_mut().unwrap_or(&mut self.collapsed);
        if !collapsed.remove(name) {
            collapsed.insert(name.to_owned());
        }
    }

    pub fn reveal(&mut self, name: &str) {
        self.collapsed.remove(name);
        if let Some(search) = &mut self.search {
            search.remove(name);
        }
    }

    fn rename(&mut self, original: &str, replacement: &str) {
        // Dissolving a group must not transfer its state to the ungrouped hosts.
        for collapsed in std::iter::once(&mut self.collapsed).chain(&mut self.search) {
            if collapsed.remove(original) && !replacement.is_empty() {
                collapsed.insert(replacement.to_owned());
            }
        }
    }
}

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
        let (change, original, target) = match dialog {
            GroupDialog::Edit { original, name } => {
                let name = name.read(cx).value().trim().to_owned();
                (
                    save_group_name(&mut groups, &mut hosts, original.as_deref(), &name),
                    original.clone(),
                    name,
                )
            }
            GroupDialog::Dissolve(original) => (
                replace_group(&mut groups, &mut hosts, original, ""),
                Some(original.clone()),
                String::new(),
            ),
        };
        if let Err(err) = change {
            self.error = Some(err.to_string());
        } else if self.persist_library(hosts, groups) {
            if let Some(original) = original {
                self.group_expansion.rename(&original, &target);
            }
            self.category = Category::Group(target);
            self.selected = None;
            self.dismiss(cx);
        }
        cx.notify();
    }

    pub(super) fn group_menu(&self, name: String, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        Popover::new(SharedString::from(format!("group-actions-pop-{name}")))
            .anchor(Anchor::TopRight)
            .appearance(false)
            .trigger(
                Button::new("group-actions")
                    .xsmall()
                    .ghost()
                    .w(px(22.))
                    .h(px(22.))
                    .rounded(px(RADIUS_SM))
                    .icon(IconName::Ellipsis)
                    .tooltip("管理分组"),
            )
            .content(move |_, _, cx| {
                let pop = cx.entity();
                let rename_view = view.clone();
                let rename_pop = pop.clone();
                let rename_group = name.clone();
                let dissolve_view = view.clone();
                let dissolve_pop = pop.clone();
                let dissolve_group = name.clone();
                crate::ui::menu_panel()
                    .min_w(px(148.))
                    .child(
                        crate::ui::menu_item_row("group-menu-rename", false)
                            .child(crate::ui::menu_label(
                                IconName::Pencil,
                                TEXT_SECONDARY,
                                "重命名分组",
                            ))
                            .on_click(move |_, w, cx| {
                                rename_pop.update(cx, |st, cx| st.dismiss(w, cx));
                                let _ = rename_view.update(cx, |this, cx| {
                                    this.edit_group(Some(rename_group.clone()), w, cx)
                                });
                            }),
                    )
                    .child(crate::ui::menu_divider())
                    .child(
                        crate::ui::menu_danger_row("group-menu-dissolve")
                            .child(crate::ui::menu_label(
                                IconName::Trash,
                                ACCENT_RED,
                                "解散分组",
                            ))
                            .on_click(move |_, w, cx| {
                                dissolve_pop.update(cx, |st, cx| st.dismiss(w, cx));
                                let _ = dissolve_view.update(cx, |this, cx| {
                                    this.dialog = Some(Dialog::Group(GroupDialog::Dissolve(
                                        dissolve_group.clone(),
                                    )));
                                    this.error = None;
                                    cx.notify();
                                });
                            }),
                    )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{BTreeSet, GroupExpansion, Host, replace_group, save_group_name};

    #[test]
    fn search_temporarily_reveals_collapsed_groups_and_preserves_independent_toggles() {
        let mut groups = GroupExpansion::default();
        assert!(!groups.is_collapsed("prod"));
        groups.toggle("prod");
        groups.toggle("");
        assert!(groups.is_collapsed("prod") && groups.is_collapsed(""));
        assert!(!groups.is_collapsed("test"));
        groups.search_changed(true);
        assert!(!groups.is_collapsed("prod"));
        groups.toggle("test");
        assert!(groups.is_collapsed("test"));
        groups.search_changed(false);
        assert!(!groups.is_collapsed("test"));
        assert!(groups.is_collapsed("prod"));
        groups.toggle("prod");
        assert!(!groups.is_collapsed("prod") && groups.is_collapsed(""));
        groups.reveal("");
        assert!(!groups.is_collapsed(""));
    }

    #[test]
    fn collapsed_group_follows_renames_but_does_not_hide_ungrouped_hosts_on_dissolution() {
        let mut groups = GroupExpansion::default();
        groups.toggle("ops");
        groups.rename("ops", "dev");
        assert!(!groups.is_collapsed("ops"));
        assert!(groups.is_collapsed("dev"));
        groups.rename("dev", "");
        assert!(!groups.is_collapsed("dev") && !groups.is_collapsed(""));
    }

    #[test]
    fn renaming_and_dissolving_a_group_preserves_host_details() {
        let mut groups = BTreeSet::from(["ops".into(), "dev".into()]);
        let host = Host {
            group: "ops".into(),
            tags: vec!["ops".into(), "shared".into()],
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
        assert_eq!(hosts[0].tags, host.tags);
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
