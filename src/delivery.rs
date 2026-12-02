#[derive(Default)]
pub enum SlackPreview {
    #[default]
    None,
    Tracked(String),
    Unconfirmed,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Final {
    None,
    Post,
    Update(String),
    Delete(String),
}

impl SlackPreview {
    pub fn finish(self, success: bool) -> Final {
        match (self, success) {
            (Self::None, true) => Final::Post,
            (Self::Tracked(ts), true) => Final::Update(ts),
            (Self::Tracked(ts), false) => Final::Delete(ts),
            _ => Final::None,
        }
    }
}
