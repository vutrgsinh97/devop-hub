use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use hub_tasks::{
    Error, Fetched, FetchedIssue, GitLabConfig, HIDDEN_FILE, ISSUES_FILE, ITEMS_FILE, IssueInfo,
    ItemKind, MrRoles, MrSnapshot, ParentIssue, RedmineConfig, Reread, SOURCES_FILE, Snapshots,
    SourceKind, TaskItem, TaskStore, now_ms,
};

fn item(id: &str, source: SourceKind, occurred_at: u64) -> TaskItem {
    TaskItem {
        id: id.to_owned(),
        source,
        // Redmine comments are dropped when a store is loaded.
        kind: match source {
            SourceKind::Gitlab => ItemKind::Comment,
            SourceKind::Redmine => ItemKind::Status,
        },
        title: "Title".to_owned(),
        reason: "New comment by An".to_owned(),
        url: "https://example.test/1".to_owned(),
        project: "group/project".to_owned(),
        actor: Some("An".to_owned()),
        role: None,
        occurred_at,
        seen_at: None,
    }
}

fn fetched(items: Vec<TaskItem>) -> Fetched {
    let mut snapshots = Snapshots::default();
    snapshots.merge_requests.insert(
        7,
        MrSnapshot {
            user_notes_count: 2,
            pipeline: None,
            roles: BTreeSet::new(),
        },
    );
    Fetched {
        items,
        snapshots,
        issues: Vec::new(),
        backfilled: Vec::new(),
        asked: Vec::new(),
        reread: Vec::new(),
        reread_authors: BTreeMap::new(),
    }
}

/// A Redmine refetch that found one issue with these notes by others.
fn found(url: &str, updated_on: u64, note_ids: &[u64], seen_before: u64) -> Fetched {
    let mut result = fetched(Vec::new());
    result.issues.push(FetchedIssue {
        info: IssueInfo {
            id: 1,
            url: url.to_owned(),
            subject: "Broken page".to_owned(),
            updated_on,
            ..IssueInfo::default()
        },
        // Odd ids are An's, even ones Binh's.
        note_authors: note_ids
            .iter()
            .map(|&id| (id, if id % 2 == 1 { "An" } else { "Binh" }.to_owned()))
            .collect(),
        seen_before,
    });
    result
}

#[test]
fn new_note_authors_follow_the_new_notes() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = redmine_store(dir.path());
    let authors = |store: &TaskStore| store.issue_cards(true)[0].new_note_authors.clone();
    let refetch = |store: &mut TaskStore, note_ids: &[u64]| {
        let batch = found(ISSUE, now_ms(), note_ids, 3);
        store.apply(SourceKind::Redmine, batch, 1).unwrap();
    };

    // Note 3 is seen already; 5 and 7 have the same author.
    refetch(&mut store, &[3, 5, 7, 8]);
    assert_eq!(authors(&store), ["An", "Binh"]);
    store.mark_notes_seen(1, 7).unwrap();
    let mut store = TaskStore::load(dir.path()).unwrap();
    assert_eq!(authors(&store), ["Binh"]);

    refetch(&mut store, &[3, 5, 7, 8, 9]);
    assert_eq!(authors(&store), ["Binh", "An"]);
    store.mark_all_seen(SourceKind::Redmine).unwrap();
    assert!(authors(&store).is_empty());

    refetch(&mut store, &[3, 5, 7, 8, 9, 11]);
    assert_eq!(authors(&store), ["An"]);
    store.hide_card(SourceKind::Redmine, ISSUE).unwrap();
    assert!(authors(&TaskStore::load(dir.path()).unwrap()).is_empty());
}

#[test]
fn due_dates_are_saved_and_older_files_without_them_still_load() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = redmine_store(dir.path());
    let mut batch = found(ISSUE, now_ms(), &[5], 0);
    batch.issues[0].info.due_date = Some("2030-01-09".to_owned());
    store.apply(SourceKind::Redmine, batch, 1).unwrap();
    let store = TaskStore::load(dir.path()).unwrap();
    let due = |store: &TaskStore| store.issue_cards(true)[0].info.due_date.clone();
    assert_eq!(due(&store).as_deref(), Some("2030-01-09"));

    // As saved before due dates and note authors were.
    let path = dir.path().join(ISSUES_FILE);
    let mut saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let issue = saved["issues"][ISSUE].as_object_mut().unwrap();
    assert!(issue.remove("dueDate").is_some());
    assert!(issue.remove("newNoteAuthors").is_some());
    fs::write(&path, saved.to_string()).unwrap();
    let store = TaskStore::load(dir.path()).unwrap();
    assert_eq!(due(&store), None);
    let card = &store.issue_cards(true)[0];
    assert_eq!(card.new_notes, 1);
    assert!(card.new_note_authors.is_empty());
}

#[test]
fn saved_issues_lacking_due_dates_or_note_authors_are_read_once_more() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = redmine_store(dir.path());
    let batch = found(ISSUE, now_ms(), &[5, 6], 0);
    store.apply(SourceKind::Redmine, batch, 1).unwrap();
    store.mark_notes_seen(1, 5).unwrap();

    // As saved by an earlier version.
    let path = dir.path().join(ISSUES_FILE);
    let mut saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert!(
        saved
            .as_object_mut()
            .unwrap()
            .remove("rereadDone")
            .is_some()
    );
    let issue = saved["issues"][ISSUE].as_object_mut().unwrap();
    assert!(issue.remove("newNoteAuthors").is_some());
    fs::write(&path, saved.to_string()).unwrap();
    let mut store = TaskStore::load(dir.path()).unwrap();
    assert_eq!(
        store.issues_to_reread(),
        Reread {
            due_dates: vec![1],
            authors: vec![1],
            parents: Vec::new(),
        }
    );

    let mut batch = fetched(Vec::new());
    batch.reread.push(IssueInfo {
        id: 1,
        url: ISSUE.to_owned(),
        subject: "Broken page".to_owned(),
        due_date: Some("2030-01-09".to_owned()),
        updated_on: now_ms(),
        ..IssueInfo::default()
    });
    // Note 5 was seen, so its author is not one of a new note.
    let authors = BTreeMap::from([(5, "An".to_owned()), (6, "Binh".to_owned())]);
    batch.reread_authors.insert(ISSUE.to_owned(), authors);
    store.apply(SourceKind::Redmine, batch, 2).unwrap();

    let store = TaskStore::load(dir.path()).unwrap();
    let card = &store.issue_cards(true)[0];
    assert_eq!(card.info.due_date.as_deref(), Some("2030-01-09"));
    assert_eq!(card.new_notes, 1);
    assert_eq!(card.new_note_authors, ["Binh"]);
    assert_eq!(store.seen_note_id(1), Some(5));
    assert_eq!(store.issues_to_reread(), Reread::default());
}

#[test]
fn saved_parents_without_a_tracker_are_read_once_more() {
    // A file saved before any re-read, and one whose first re-read is done already.
    for reread_done in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut store = redmine_store(dir.path());
        assert_eq!(store.issues_to_reread(), Reread::default());
        let mut batch = found(ISSUE, now_ms(), &[], 0);
        batch.issues[0].info.due_date = Some("2030-01-09".to_owned());
        batch.issues[0].info.parent = Some(ParentIssue {
            id: 5000,
            subject: "Epic".to_owned(),
            tracker: None,
        });
        let info = batch.issues[0].info.clone();
        store.apply(SourceKind::Redmine, batch, 1).unwrap();

        let path = dir.path().join(ISSUES_FILE);
        let mut saved: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        let flags = saved.as_object_mut().unwrap();
        assert!(flags.remove("parentRereadDone").is_some());
        if !reread_done {
            assert!(flags.remove("rereadDone").is_some());
        }
        fs::write(&path, saved.to_string()).unwrap();
        let mut store = TaskStore::load(dir.path()).unwrap();
        let wanted = Reread {
            parents: vec![1],
            ..Reread::default()
        };
        assert_eq!(store.issues_to_reread(), wanted);

        // Redmine still names no tracker: it is not asked for a second time.
        let mut batch = fetched(Vec::new());
        batch.reread.push(info);
        store.apply(SourceKind::Redmine, batch, 2).unwrap();
        let store = TaskStore::load(dir.path()).unwrap();
        assert_eq!(store.issues_to_reread(), Reread::default());
    }
}

#[test]
fn new_notes_are_counted_until_marked_seen_and_survive_a_reload() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = TaskStore::load(dir.path()).unwrap();
    store
        .set_redmine(RedmineConfig {
            enabled: true,
            url: "https://redmine.test".to_owned(),
        })
        .unwrap();
    let url = "https://redmine.test/issues/1";
    let new_notes = |store: &TaskStore| store.issue_cards(true)[0].new_notes;
    let refetch = |store: &mut TaskStore, note_ids: &[u64], seen_before| {
        let result = found(url, now_ms(), note_ids, seen_before);
        store.apply(SourceKind::Redmine, result, 1).unwrap();
    };

    // Note 3 is older than what the first refetch asked from.
    refetch(&mut store, &[3, 5, 8], 3);
    assert_eq!(new_notes(&store), 2);
    assert_eq!(store.unseen(SourceKind::Redmine), 1);
    assert_eq!(store.seen_note_id(1), Some(3));
    // A later refetch keeps what was seen, whatever it asked from.
    refetch(&mut store, &[3, 5, 8, 9], 9);
    assert_eq!(new_notes(&store), 3);

    store.mark_notes_seen(1, 9).unwrap();
    store.mark_notes_seen(404, 9).unwrap();
    let mut store = TaskStore::load(dir.path()).unwrap();
    assert_eq!(store.seen_note_id(1), Some(9));
    assert_eq!(store.unseen(SourceKind::Redmine), 0);
    // Seen does not hide.
    assert_eq!(store.issue_cards(false).len(), 1);
    assert_eq!(new_notes(&store), 0);

    // Another server's issue 1 is another issue.
    store
        .set_redmine(RedmineConfig {
            enabled: true,
            url: "https://other.test".to_owned(),
        })
        .unwrap();
    assert!(store.issue_cards(true).is_empty());
}

#[test]
fn marking_below_the_newest_note_keeps_the_later_ones_new() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = TaskStore::load(dir.path()).unwrap();
    store
        .set_redmine(RedmineConfig {
            enabled: true,
            url: "https://redmine.test".to_owned(),
        })
        .unwrap();
    let url = "https://redmine.test/issues/1";
    let new_notes = |store: &TaskStore| store.issue_cards(true)[0].new_notes;
    let first = found(url, now_ms(), &[3, 5, 8], 3);
    store.apply(SourceKind::Redmine, first, 1).unwrap();

    // A panel loaded before note 8 was written.
    store.mark_notes_seen(1, 5).unwrap();
    let mut store = TaskStore::load(dir.path()).unwrap();
    assert_eq!(new_notes(&store), 1);
    assert_eq!(store.seen_note_id(1), Some(5));
    // An even older one takes nothing back.
    store.mark_notes_seen(1, 4).unwrap();
    assert_eq!(new_notes(&store), 1);
    assert_eq!(store.seen_note_id(1), Some(5));

    // A panel that already shows note 12, which no refetch has found yet.
    store.mark_notes_seen(1, 12).unwrap();
    assert_eq!(new_notes(&store), 0);
    let next = found(url, now_ms(), &[3, 5, 8, 12, 13], 3);
    store.apply(SourceKind::Redmine, next, 2).unwrap();
    assert_eq!(new_notes(&store), 1);
}

#[test]
fn marking_all_of_redmine_seen_also_marks_the_new_notes() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = TaskStore::load(dir.path()).unwrap();
    let url = "https://example.test/1";
    let mut batch = found(url, now_ms(), &[3, 5], 3);
    batch.items.push(item("r1", SourceKind::Redmine, 1));
    store.apply(SourceKind::Redmine, batch, 1).unwrap();
    assert_eq!(store.unseen(SourceKind::Redmine), 2);

    store.mark_all_seen(SourceKind::Gitlab).unwrap();
    assert_eq!(store.unseen(SourceKind::Redmine), 2);

    store.mark_all_seen(SourceKind::Redmine).unwrap();
    let store = TaskStore::load(dir.path()).unwrap();
    assert_eq!(store.unseen(SourceKind::Redmine), 0);
    // The card stays listed, with its seen item.
    let cards = store.issue_cards(false);
    assert_eq!(cards[0].new_notes, 0);
    assert!(cards[0].items[0].seen_at.is_some());
}

#[test]
fn a_failed_write_of_the_issues_keeps_the_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = TaskStore::load(dir.path()).unwrap();
    // A folder where the file belongs makes the final rename fail.
    fs::create_dir(dir.path().join(ISSUES_FILE)).unwrap();
    let mut batch = found("https://example.test/1", now_ms(), &[3], 0);
    batch.items.push(item("r1", SourceKind::Redmine, 1));

    let result = store.apply(SourceKind::Redmine, batch, 100);
    assert!(matches!(result, Err(Error::Io { .. })), "{result:?}");
    assert_eq!(store.last_refetch(SourceKind::Redmine), None);
    assert!(store.items(None, None).is_empty());
    assert!(store.issue_cards(true).is_empty());
    assert!(!dir.path().join(ITEMS_FILE).exists());
}

#[test]
fn only_issues_with_nothing_unseen_and_no_update_for_30_days_are_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let day = 24 * 60 * 60 * 1000;
    let long_ago = now_ms() - 31 * day;
    let lately = now_ms() - 29 * day;
    let mut batch = fetched(vec![item("r1", SourceKind::Redmine, 1)]);
    let issues = [
        ("idle", long_ago, vec![]),
        ("recent", lately, vec![]),
        ("noted", long_ago, vec![4]),
        // The address of the unseen item.
        ("https://example.test/1", long_ago, vec![]),
    ];
    for (url, updated_on, note_ids) in issues {
        batch
            .issues
            .extend(found(url, updated_on, &note_ids, 0).issues);
    }
    let mut store = TaskStore::load(dir.path()).unwrap();
    store.apply(SourceKind::Redmine, batch, 1).unwrap();

    let mut urls: Vec<String> = store
        .issue_cards(true)
        .into_iter()
        .map(|card| card.info.url)
        .collect();
    urls.sort();
    assert_eq!(urls, ["https://example.test/1", "noted", "recent"]);
}

#[test]
fn old_redmine_comments_are_removed_on_load_and_other_items_get_a_card() {
    let dir = tempfile::tempdir().unwrap();
    let mut comment = item("note", SourceKind::Redmine, 1);
    comment.kind = ItemKind::Comment;
    let mut status = item("status", SourceKind::Redmine, 2);
    status.url = "https://redmine.test/issues/7".to_owned();
    let items = vec![comment, status, item("gitlab", SourceKind::Gitlab, 3)];
    let mut store = TaskStore::load(dir.path()).unwrap();
    store.apply(SourceKind::Gitlab, fetched(items), 1).unwrap();

    let store = TaskStore::load(dir.path()).unwrap();
    assert_eq!(ids(store.items(None, None)), ["gitlab", "status"]);
    let saved = fs::read_to_string(dir.path().join(ITEMS_FILE)).unwrap();
    assert!(!saved.contains("\"note\""), "{saved}");

    // No refetch has saved its issue yet: the card says what the item knows.
    let cards = store.issue_cards(false);
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].info.id, 7);
    assert_eq!(cards[0].info.subject, "Title");
    assert_eq!(cards[0].items[0].id, "status");
}

const DAY: u64 = 24 * 60 * 60 * 1000;
const SERVER: &str = "https://redmine.test";
const ISSUE: &str = "https://redmine.test/issues/1";

fn redmine_store(dir: &std::path::Path) -> TaskStore {
    let mut store = TaskStore::load(dir).unwrap();
    store
        .set_redmine(RedmineConfig {
            enabled: true,
            url: SERVER.to_owned(),
        })
        .unwrap();
    store
}

fn row(id: &str, source: SourceKind, url: &str, occurred_at: u64) -> TaskItem {
    let mut row = item(id, source, occurred_at);
    row.url = url.to_owned();
    row
}

#[test]
fn a_hidden_issue_comes_back_for_a_new_item_or_note_or_when_unhidden() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = redmine_store(dir.path());
    let mut batch = found(ISSUE, now_ms(), &[3, 5], 3);
    batch
        .items
        .push(row("a", SourceKind::Redmine, ISSUE, now_ms() - DAY));
    store.apply(SourceKind::Redmine, batch, 1).unwrap();

    let hide = |store: &mut TaskStore| store.hide_card(SourceKind::Redmine, ISSUE).unwrap();
    let listed = |store: &TaskStore| store.issue_cards(false).len();
    hide(&mut store);
    assert_eq!(store.unseen(SourceKind::Redmine), 0);
    let mut store = TaskStore::load(dir.path()).unwrap();
    assert_eq!(listed(&store), 0);
    let all = store.issue_cards(true);
    assert!(all[0].hidden);
    assert_eq!(all[0].new_notes, 0);

    // Nothing new: it stays hidden.
    let mut batch = found(ISSUE, now_ms(), &[3, 5], 3);
    batch
        .items
        .push(row("a", SourceKind::Redmine, ISSUE, now_ms() - DAY));
    store.apply(SourceKind::Redmine, batch, 2).unwrap();
    assert_eq!(listed(&store), 0);

    // A new item, even one from before the hiding.
    let mut batch = found(ISSUE, now_ms(), &[3, 5], 3);
    batch
        .items
        .push(row("late", SourceKind::Redmine, ISSUE, now_ms() - DAY));
    assert_eq!(store.apply(SourceKind::Redmine, batch, 3).unwrap(), 1);
    assert_eq!(listed(&store), 1);
    assert!(!store.issue_cards(false)[0].hidden);

    // A new note, which marking seen does not hide again.
    hide(&mut store);
    let batch = found(ISSUE, now_ms(), &[3, 5, 9], 3);
    store.apply(SourceKind::Redmine, batch, 4).unwrap();
    assert_eq!(listed(&store), 1);
    store.mark_notes_seen(1, 9).unwrap();
    assert_eq!(listed(&store), 1);

    hide(&mut store);
    assert_eq!(listed(&store), 0);
    store.unhide_card(SourceKind::Redmine, ISSUE).unwrap();
    assert_eq!(listed(&TaskStore::load(dir.path()).unwrap()), 1);
}

#[test]
fn hiding_a_merge_request_covers_its_comments_and_only_them() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = TaskStore::load(dir.path()).unwrap();
    let mr = "https://gitlab.test/g/p/-/merge_requests/1";
    let other = "https://gitlab.test/g/p/-/merge_requests/12";
    let comment = format!("{mr}#note_5");
    let items = vec![
        row("status", SourceKind::Gitlab, mr, 1),
        row("comment", SourceKind::Gitlab, &comment, 2),
        row("other", SourceKind::Gitlab, other, 3),
    ];
    store.apply(SourceKind::Gitlab, fetched(items), 1).unwrap();

    store.hide_card(SourceKind::Gitlab, mr).unwrap();
    assert_eq!(ids(store.items(None, Some(false))), ["other"]);
    assert!(store.is_hidden(SourceKind::Gitlab, &comment));
    assert!(!store.is_hidden(SourceKind::Gitlab, other));

    // A refetch of the other source brings nothing back.
    store
        .apply(SourceKind::Redmine, fetched(Vec::new()), 2)
        .unwrap();
    assert!(store.is_hidden(SourceKind::Gitlab, mr));

    let later = format!("{mr}#note_6");
    // Dated before the hiding, as a status can be.
    let news = vec![row("later", SourceKind::Gitlab, &later, 1)];
    store.apply(SourceKind::Gitlab, fetched(news), 3).unwrap();
    assert!(!store.is_hidden(SourceKind::Gitlab, mr));
}

#[test]
fn a_hidden_card_is_forgotten_once_nothing_points_to_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = redmine_store(dir.path());
    let hidden = || fs::read_to_string(dir.path().join(HIDDEN_FILE)).unwrap();
    // Nothing is saved about it, so there is nothing to remember.
    store
        .hide_card(SourceKind::Redmine, "https://redmine.test/issues/404")
        .unwrap();
    assert!(!hidden().contains("404"), "{}", hidden());

    let batch = found(ISSUE, now_ms(), &[], 0);
    store.apply(SourceKind::Redmine, batch, 1).unwrap();
    store.hide_card(SourceKind::Redmine, ISSUE).unwrap();
    assert!(hidden().contains(ISSUE));

    // Another address drops the saved issues, and no item is left.
    store
        .set_redmine(RedmineConfig {
            enabled: true,
            url: "https://other.test".to_owned(),
        })
        .unwrap();
    assert!(!hidden().contains(ISSUE), "{}", hidden());
}

#[test]
fn a_hidden_card_is_forgotten_when_its_seen_items_expire() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = TaskStore::load(dir.path()).unwrap();
    let mr = "https://gitlab.test/g/p/-/merge_requests/1";
    let items = vec![row("a", SourceKind::Gitlab, mr, 1)];
    store.apply(SourceKind::Gitlab, fetched(items), 1).unwrap();
    store.hide_card(SourceKind::Gitlab, mr).unwrap();

    // As if it had been hidden, and so seen, 31 days ago.
    let path = dir.path().join(ITEMS_FILE);
    let mut saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    saved["items"][0]["seenAt"] = (now_ms() - 31 * DAY).into();
    fs::write(&path, saved.to_string()).unwrap();
    let mut store = TaskStore::load(dir.path()).unwrap();
    assert!(store.is_hidden(SourceKind::Gitlab, mr));

    store
        .apply(SourceKind::Gitlab, fetched(Vec::new()), 2)
        .unwrap();
    assert!(store.items(None, None).is_empty());
    assert!(!store.is_hidden(SourceKind::Gitlab, mr));
    let hidden = fs::read_to_string(dir.path().join(HIDDEN_FILE)).unwrap();
    assert!(!hidden.contains(mr), "{hidden}");
}

#[test]
fn an_idle_issue_marked_during_a_refetch_keeps_its_card_info() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = redmine_store(dir.path());
    let mut batch = found(ISSUE, now_ms() - 40 * DAY, &[], 0);
    batch.items.push(row("a", SourceKind::Redmine, ISSUE, 1));
    store.apply(SourceKind::Redmine, batch, 1).unwrap();

    // The refetch starts while the item is unseen, so it does not ask for the issue.
    let asked = store.issues_to_backfill(now_ms());
    assert!(asked.is_empty());
    store.hide_card(SourceKind::Redmine, ISSUE).unwrap();
    store
        .apply(SourceKind::Redmine, fetched(Vec::new()), 2)
        .unwrap();
    let cards = store.issue_cards(true);
    assert_eq!(cards[0].info.subject, "Broken page");
    assert!(cards[0].hidden);

    // The next one asks; an issue the server no longer shows is then dropped.
    let mut batch = fetched(Vec::new());
    batch.asked = store.issues_to_backfill(now_ms());
    assert_eq!(batch.asked, [1]);
    store.apply(SourceKind::Redmine, batch, 3).unwrap();
    assert_eq!(store.issue_cards(true)[0].info.subject, "Title");
}

#[test]
fn a_backfilled_issue_counts_only_notes_found_after_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = redmine_store(dir.path());
    let rows = vec![
        row("a", SourceKind::Redmine, ISSUE, 1),
        row("b", SourceKind::Redmine, ISSUE, 2),
        // Another server's number is not asked for.
        row("c", SourceKind::Redmine, "https://old.test/issues/9", 3),
    ];
    store.apply(SourceKind::Redmine, fetched(rows), 1).unwrap();
    assert_eq!(store.issues_to_backfill(now_ms()), [1]);

    // Idle for long and with nothing unseen: it must survive the cleanup of this refetch,
    // and is read again by the next one, whose cleanup drops it.
    store.mark_all_seen(SourceKind::Redmine).unwrap();
    let mut batch = fetched(Vec::new());
    batch.backfilled.push(IssueInfo {
        id: 1,
        url: ISSUE.to_owned(),
        tracker: Some("Bug".to_owned()),
        updated_on: now_ms() - 40 * DAY,
        ..IssueInfo::default()
    });
    store.apply(SourceKind::Redmine, batch, 500).unwrap();
    let mut store = TaskStore::load(dir.path()).unwrap();
    let card = |store: &TaskStore| {
        let cards = store.issue_cards(false);
        cards
            .into_iter()
            .find(|card| card.info.url == ISSUE)
            .unwrap()
    };
    assert_eq!(card(&store).info.tracker.as_deref(), Some("Bug"));
    assert_eq!(card(&store).new_notes, 0);
    assert_eq!(card(&store).items.len(), 2);
    assert_eq!(store.notes_seen_until().get(&1), Some(&500));
    assert_eq!(store.issues_to_backfill(now_ms()), [1]);

    // A later refetch found note 7 from before the backfill and note 8 after it.
    let batch = found(ISSUE, now_ms(), &[7, 8], 7);
    store.apply(SourceKind::Redmine, batch, 600).unwrap();
    assert_eq!(card(&store).new_notes, 1);
    assert_eq!(store.seen_note_id(1), Some(7));
    assert!(store.notes_seen_until().is_empty());
    assert!(store.issues_to_backfill(now_ms()).is_empty());
}

fn ids(items: Vec<TaskItem>) -> Vec<String> {
    items.into_iter().map(|item| item.id).collect()
}

#[test]
fn items_cursors_and_snapshots_survive_a_reload_without_duplicates() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = TaskStore::load(dir.path()).unwrap();
    assert!(store.items(None, None).is_empty());
    assert_eq!(store.since(SourceKind::Gitlab, 700_000_000), 95_200_000); // 7 days back

    let first = fetched(vec![
        item("a", SourceKind::Gitlab, 1),
        item("b", SourceKind::Gitlab, 2),
    ]);
    assert_eq!(store.apply(SourceKind::Gitlab, first, 100).unwrap(), 2);
    let again = fetched(vec![
        item("a", SourceKind::Gitlab, 1),
        item("c", SourceKind::Gitlab, 3),
        item("c", SourceKind::Gitlab, 3),
    ]);
    assert_eq!(store.apply(SourceKind::Gitlab, again, 200).unwrap(), 1);

    let store = TaskStore::load(dir.path()).unwrap();
    assert_eq!(ids(store.items(None, None)), ["c", "b", "a"]);
    assert_eq!(store.last_refetch(SourceKind::Gitlab), Some(200));
    assert_eq!(store.since(SourceKind::Gitlab, 999), 200);
    assert_eq!(store.last_refetch(SourceKind::Redmine), None);
    assert_eq!(store.snapshots(), &fetched(Vec::new()).snapshots);
}

#[test]
fn seen_items_are_filtered_counted_and_pruned_after_30_days() {
    let dir = tempfile::tempdir().unwrap();
    let day = 24 * 60 * 60 * 1000;
    let mut long_seen = item("old", SourceKind::Gitlab, 1);
    long_seen.seen_at = Some(now_ms() - 31 * day);
    let mut lately_seen = item("lately", SourceKind::Gitlab, 2);
    lately_seen.seen_at = Some(now_ms() - 29 * day);
    let items = vec![
        long_seen,
        lately_seen,
        item("g1", SourceKind::Gitlab, 3),
        item("g2", SourceKind::Gitlab, 4),
        item("r1", SourceKind::Redmine, 5),
    ];
    let mut store = TaskStore::load(dir.path()).unwrap();
    store.apply(SourceKind::Gitlab, fetched(items), 1).unwrap();
    assert_eq!(
        store.items(None, Some(true)).len(),
        1,
        "the old one is gone"
    );

    store
        .mark_seen(&["g1".to_owned(), "missing".to_owned()])
        .unwrap();
    assert_eq!(
        ids(store.items(Some(SourceKind::Gitlab), Some(false))),
        ["g2"]
    );
    assert_eq!(store.unseen(SourceKind::Redmine), 1);

    store.mark_all_seen(SourceKind::Gitlab).unwrap();
    assert_eq!(store.unseen(SourceKind::Gitlab), 0);
    assert_eq!(store.unseen(SourceKind::Redmine), 1);
    let store = TaskStore::load(dir.path()).unwrap();
    assert_eq!(ids(store.items(None, Some(false))), ["r1"]);
}

#[test]
fn a_failed_write_keeps_memory_unchanged_and_leaves_no_temp_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = TaskStore::load(dir.path()).unwrap();
    // A folder where the file belongs makes the final rename fail.
    fs::create_dir(dir.path().join(ITEMS_FILE)).unwrap();

    let result = store.apply(
        SourceKind::Gitlab,
        fetched(vec![item("a", SourceKind::Gitlab, 1)]),
        100,
    );
    assert!(matches!(result, Err(Error::Io { .. })), "{result:?}");
    assert!(store.items(None, None).is_empty());
    assert_eq!(store.last_refetch(SourceKind::Gitlab), None);
    assert_eq!(store.snapshots(), &Snapshots::default());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn broken_or_unknown_files_are_errors() {
    for name in [ITEMS_FILE, ISSUES_FILE, HIDDEN_FILE, SOURCES_FILE] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(name), "{").unwrap();
        assert!(matches!(
            TaskStore::load(dir.path()),
            Err(Error::Json { .. })
        ));
        fs::write(dir.path().join(name), r#"{"version": 2, "items": 5}"#).unwrap();
        assert!(matches!(
            TaskStore::load(dir.path()),
            Err(Error::UnsupportedVersion { version: 2, .. })
        ));
    }
}

#[test]
fn settings_saved_without_roles_watch_all_of_them() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(SOURCES_FILE);
    let saved = r#"{"version": 1, "gitlab": {"enabled": true, "host": "gitlab.test"}}"#;
    fs::write(&file, saved).unwrap();
    let mut store = TaskStore::load(dir.path()).unwrap();
    assert_eq!(store.configs().gitlab.roles, MrRoles::default());

    let mut gitlab = store.configs().gitlab.clone();
    gitlab.roles.reviewer = false;
    store.set_gitlab(gitlab.clone()).unwrap();
    let store = TaskStore::load(dir.path()).unwrap();
    assert_eq!(store.configs().gitlab, gitlab);
}

#[test]
fn settings_are_checked_saved_and_a_new_address_starts_over() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = TaskStore::load(dir.path()).unwrap();
    let gitlab = |host: &str| GitLabConfig {
        enabled: true,
        host: host.to_owned(),
        roles: MrRoles::default(),
    };
    let redmine = |url: &str| RedmineConfig {
        enabled: true,
        url: url.to_owned(),
    };
    for wrong in ["", "-x", "https://gitlab.test", "a b", "a/b", "me@host"] {
        let result = store.set_gitlab(gitlab(wrong));
        assert!(matches!(result, Err(Error::InvalidHost)), "{wrong:?}");
    }
    for wrong in [
        "",
        "redmine.test",
        "ftp://redmine.test",
        "https://",
        "https://me:secret@redmine.test",
        "https://redmine.test/?key=1",
    ] {
        let result = store.set_redmine(redmine(wrong));
        assert!(matches!(result, Err(Error::InvalidUrl)), "{wrong:?}");
    }

    store.set_gitlab(gitlab(" gitlab.test ")).unwrap();
    store
        .set_redmine(redmine("https://redmine.test/sub/"))
        .unwrap();
    store
        .apply(SourceKind::Gitlab, fetched(Vec::new()), 100)
        .unwrap();
    // Saving the same host again changes nothing else.
    store.set_gitlab(gitlab("gitlab.test")).unwrap();
    assert_eq!(store.last_refetch(SourceKind::Gitlab), Some(100));

    store.set_gitlab(gitlab("other.test:8443")).unwrap();
    let store = TaskStore::load(dir.path()).unwrap();
    assert_eq!(store.last_refetch(SourceKind::Gitlab), None);
    assert_eq!(store.snapshots(), &Snapshots::default());
    assert_eq!(store.configs().gitlab, gitlab("other.test:8443"));
    assert_eq!(store.configs().redmine.url, "https://redmine.test/sub");
}
