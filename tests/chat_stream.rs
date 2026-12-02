use lauren::delivery::{Final, SlackPreview};

#[test]
fn slack_finish_updates_same_message_and_failure_cleans_it() {
    let draft = SlackPreview::Tracked("123.456".into());
    assert_eq!(draft.finish(true), Final::Update("123.456".into()));
    assert_eq!(
        SlackPreview::Tracked("123.456".into()).finish(false),
        Final::Delete("123.456".into())
    );
}

#[test]
fn slack_unknown_create_never_duplicates_and_failed_generation_never_posts() {
    assert_eq!(SlackPreview::Unconfirmed.finish(true), Final::None);
    assert_eq!(SlackPreview::Unconfirmed.finish(false), Final::None);
    assert_eq!(SlackPreview::None.finish(true), Final::Post);
    assert_eq!(SlackPreview::None.finish(false), Final::None);
}
