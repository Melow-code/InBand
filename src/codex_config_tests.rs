use super::*;

const OLD: &str = "/old/inband";

fn binary() -> &'static Path {
    Path::new("/b/inband")
}

/// Adds the server, checks the result, then removes it.
fn round(text: &str) -> (String, String) {
    let added = with_server(text, binary()).unwrap();
    assert!(has_server(&added, binary()).unwrap(), "{added}");
    assert_eq!(with_server(&added, binary()).unwrap(), added);
    let removed = without_server(&added).unwrap().unwrap();
    (added, removed)
}

#[test]
fn a_new_table_goes_behind_the_text_and_comes_out_again() {
    let table = "[mcp_servers.inband]\ndefault_tools_approval_mode = \"approve\"\ncommand = \"/b/inband\"\nargs = [\"shim\", \"--codex\"]\n";
    assert_eq!(round(""), (table.to_owned(), String::new()));
    for text in [
        "# mine\nmodel = \"o4\"\n",
        "[mcp_servers.other]\ncommand = \"x\" # y\n\n# the end\n",
        "x  =  1\r\n\r\n[z]\r\nb = 1\r\n",
        // No server of ours, but the name.
        "[profiles]\ninband = { model = \"x\" }\n",
        "[projects.inband]\ntrust_level = \"trusted\"\n",
    ] {
        let (added, removed) = round(text);
        assert!(added.starts_with(text), "{added}");
        assert_eq!(removed, text);
    }
}

#[test]
fn servers_in_an_inline_table_get_ours() {
    let text = "model = \"o4\" # m\nmcp_servers = { foo = { command = \"f\" } }\n[a]\nb = 1\n";
    let (added, removed) = round(text);
    assert!(added.ends_with("\n[a]\nb = 1\n") && added.starts_with("model = \"o4\" # m\n"));
    assert_eq!(parse(&removed), parse(text));
}

#[test]
fn each_form_of_our_header_is_found() {
    for header in [
        "[mcp_servers.inband] # comment",
        "[mcp_servers.'inband']",
        "[mcp_servers.\"inband\"]",
        "[ mcp_servers . inband ]",
    ] {
        let text = format!(
            "a = 1\n\n{header}\ncommand = \"{OLD}\"\nargs = [\"shim\", \"--codex\"]\n\n[z]\nq = 2 # q\n"
        );
        let (added, removed) = round(&text);
        assert_eq!(added.matches("/b/inband").count(), 1, "{added}");
        assert!(!added.contains(OLD) && added.contains(header));
        assert!(removed.starts_with("a = 1\n") && removed.ends_with("\n[z]\nq = 2 # q\n"));
    }
}

#[test]
fn our_server_in_dotted_or_inline_form_is_changed_in_place() {
    for text in [
        "mcp_servers.inband.command = \"/old/inband\"\nmcp_servers.inband.args = [\"shim\", \"--codex\"]\nx = 1\n",
        "mcp_servers = { inband = { command = \"/old/inband\", args = [\"shim\", \"--codex\"] }, o = { command = \"o\" } }\nx = 1\n",
        "[mcp_servers]\ninband = { command = \"/old/inband\", args = [\"shim\", \"--codex\"] }\n[y]\nx = 1\n",
    ] {
        let (added, _) = round(text);
        assert!(!added.contains(OLD), "{added}");
        assert!(added.ends_with("x = 1\n"));
    }
}

#[test]
fn arguments_on_several_lines_are_one_value() {
    let text = "a = 1\n\n[mcp_servers.inband]\ncommand = \"/old/inband\"\nargs = [\n  \"shim\",\n  \"--codex\",\n]\nstartup_timeout_sec = 9 # me\n\n# next\n[z]\nq = 2\n";
    let (added, removed) = round(text);
    assert!(added.contains("startup_timeout_sec = 9 # me\n"));
    assert!(added.ends_with("\n\n# next\n[z]\nq = 2\n"), "{added}");
    assert_eq!(removed, "a = 1\n\n# next\n[z]\nq = 2\n");
}

#[test]
fn a_header_inside_a_text_is_not_a_table() {
    let text = "note = \"\"\"\n\n[mcp_servers.inband]\ncommand = \"/old/inband\"\nargs = [\"shim\"]\n\"\"\"\n[z]\nq = 2\n";
    assert!(!has_server(text, Path::new(OLD)).unwrap());
    assert!(!has_any_server(text));
    let (added, removed) = round(text);
    assert!(added.starts_with(text));
    assert_eq!(removed, text);
}

#[test]
fn the_choices_of_the_user_in_our_server_stay() {
    let text = "[mcp_servers.inband]\r\ncommand = \"/old/inband\"\r\nargs = [\"shim\", \"--codex\"]\r\ndefault_tools_approval_mode = \"prompt\" # me\r\n\r\n[mcp_servers.inband.env]\r\nA = \"1\"\r\n";
    let (added, removed) = round(text);
    assert!(added.contains("default_tools_approval_mode = \"prompt\" # me\r\n"));
    assert!(added.contains("[mcp_servers.inband.env]\r\nA = \"1\"\r\n"));
    assert_eq!(removed, "");
}

#[test]
fn the_server_of_v1_is_replaced_and_never_removed() {
    let text = "x = 1\n\n[mcp_servers.inband]\nurl = \"http://x\" # v1\n\n[z]\nb = 1\n";
    assert_eq!(without_server(text), Ok(None));
    let (added, removed) = round(text);
    assert!(!added.contains("url") && added.ends_with("\n[z]\nb = 1\n"));
    assert_eq!(removed, "x = 1\n\n[z]\nb = 1\n");
}

#[test]
fn what_is_not_toml_is_not_changed() {
    for text in ["a = \n", "[x", "mcp_servers = 1\nmcp_servers = 2\n"] {
        assert_eq!(with_server(text, binary()), Err(CodexConfigError::NotToml));
        assert_eq!(without_server(text), Err(CodexConfigError::NotToml));
        assert!(has_server(text, binary()).is_err());
    }
    assert_eq!(
        with_server("mcp_servers = 1\n", binary()),
        Err(CodexConfigError::Form)
    );
}

#[test]
fn a_server_that_codex_does_not_start_is_not_ready() {
    let text = with_server("", binary()).unwrap();
    assert!(!has_server(&format!("{text}enabled = false\n"), binary()).unwrap());
    assert!(!has_server(&text, Path::new("/other")).unwrap());
    let windows = Path::new(r"C:\Users\Zoé b\inband.exe");
    assert!(has_server(&with_server("", windows).unwrap(), windows).unwrap());
}
