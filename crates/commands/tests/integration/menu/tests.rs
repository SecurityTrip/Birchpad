use birchpad_commands::*;

#[test]
fn has_notepad_plus_plus_top_level_menus() {
    let titles: Vec<String> = main_menu().into_iter().map(|menu| menu.title).collect();
    assert_eq!(
        titles,
        [
            "File", "Edit", "Search", "View", "Encoding", "Language", "Settings", "Tools", "Macro",
            "Run", "Plugins", "Window", "Help"
        ]
    );
}

#[test]
fn birch_hub_is_a_single_help_command() {
    let id = "help.birch-hub";
    let spec = find(id).expect("Birch Hub belongs to the workspace");
    assert_eq!(spec.scope, Scope::Workspace);
    assert_eq!(MenuItem::command(id).label(), Some("Birch Hub..."));
    let mut locations = Vec::new();
    for menu in main_menu() {
        for item in menu.invocations() {
            if item.command == id {
                locations.push(menu.title.clone());
            }
        }
    }
    assert_eq!(locations, ["Help"]);
    assert!(find("help.birch-hub.").is_none());
}

#[test]
fn labels_come_from_the_item_or_the_catalog() {
    let titled = MenuItem::Command {
        invocation: Invocation::new("file.new"),
        label: None,
    };
    assert_eq!(titled.label(), Some("New"));
    let labelled = MenuItem::Command {
        invocation: Invocation::new("file.new"),
        label: Some("Another".into()),
    };
    assert_eq!(labelled.label(), Some("Another"));
    // A command the catalog does not know has no label of its own; a separator none.
    let unknown = MenuItem::Command {
        invocation: Invocation::new("no.such"),
        label: None,
    };
    assert_eq!(unknown.label(), None);
    assert_eq!(MenuItem::Separator.label(), None);
}

#[test]
fn every_menu_command_exists_and_has_a_label() {
    for menu in main_menu() {
        for invocation in menu.invocations() {
            assert!(
                find(&invocation.command).is_some(),
                "unknown command {} in menu {}",
                invocation.command,
                menu.title
            );
        }
        fn check(menu: &Menu) {
            for item in &menu.items {
                match item {
                    MenuItem::Command { .. } => assert!(item.label().is_some()),
                    MenuItem::Submenu(sub) => check(sub),
                    _ => {}
                }
            }
        }
        check(&menu);
    }
}

#[test]
fn compare_commands_are_grouped_in_tools_not_plugins() {
    let menus = main_menu();
    let tools = menus.iter().find(|menu| menu.title == "Tools").unwrap();
    let plugins = menus.iter().find(|menu| menu.title == "Plugins").unwrap();
    let compare = tools
        .items
        .iter()
        .find_map(|item| match item {
            MenuItem::Submenu(menu) if menu.title == "Compare" => Some(menu),
            _ => None,
        })
        .unwrap();
    let ids = compare.invocations();
    assert_eq!(ids[0].command, "compare.choose-tab");
    assert_eq!(ids[1].command, "tools.compare-files");
    let MenuItem::Submenu(sources) = &compare.items[2] else {
        panic!("current document sources belong in a submenu");
    };
    assert_eq!(
        sources
            .invocations()
            .iter()
            .map(|i| i.command.as_str())
            .collect::<Vec<_>>(),
        [
            "compare.with-saved",
            "compare.with-clipboard",
            "compare.with-git"
        ],
    );
    assert!(
        !plugins
            .invocations()
            .iter()
            .any(|i| i.command.starts_with("compare."))
    );
    assert!(find("compare.compare").is_some(), "keep the old command ID");
}
