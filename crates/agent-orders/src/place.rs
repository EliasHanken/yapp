//! Hashes, and the place an order or an answer belongs to.

use ring::digest::{SHA256, digest};
use yapp_domain::{ChannelId, ClientMessageId, MessageId, UserId, WorkspaceId, clean_file_name};

use crate::bytes::{Malformed, Reader, Writer};
use crate::keys::AgentKeyFingerprint;

pub(crate) fn sha256(bytes: &[u8]) -> [u8; 32] {
    let mut hash = [0; 32];
    hash.copy_from_slice(digest(&SHA256, bytes).as_ref());
    hash
}

macro_rules! hash_type {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        pub struct $name([u8; 32]);

        impl $name {
            /// One that was kept, or came from another program.
            pub const fn from_bytes(hash: [u8; 32]) -> Self {
                Self(hash)
            }

            pub const fn as_bytes(&self) -> &[u8; 32] {
                &self.0
            }
        }

        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, concat!(stringify!($name), "("))?;
                self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))?;
                write!(f, ")")
            }
        }
    };
}
pub(crate) use hash_type;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("this isn't a server's address")]
pub struct BadAddress;

hash_type!(
    /// SHA-256 of a text's exact UTF-8 bytes, formatting signs and all. Nothing is trimmed or changed first, so hash
    /// the text as it's sent.
    TextHash
);
hash_type!(
    /// SHA-256 of what's in a file: of the bytes on the disk before it's uploaded, or of those
    /// that were downloaded.
    ContentHash
);
hash_type!(
    /// Of a file's name and what's in it. [`File::hash`] makes it.
    FileHash
);
hash_type!(
    /// Of everything that was handed in. [`crate::WholeMessage::hash_as_handed_in`] makes it.
    HandedInHash
);
hash_type!(
    /// Of all of the message that an order answers. [`crate::WholeMessage::hash_as_answered`]
    /// makes it.
    AnsweredHash
);
hash_type!(
    /// SHA-256 of the signed bytes of one thing the agent said. The agent gets it when it
    /// signs, the app only from a check ([`crate::CheckedSaid`]).
    SaidHash
);
hash_type!(
    /// Which server: a hash of the address that this side itself connects to, never of what
    /// a server says its name is.
    ServerFingerprint
);

impl TextHash {
    pub fn of(text: &str) -> TextHash {
        TextHash(sha256(text.as_bytes()))
    }
}

impl ContentHash {
    /// Of a file that's in memory. For a large one, hash it in parts and use
    /// [`from_bytes`](Self::from_bytes).
    pub fn of(file: &[u8]) -> ContentHash {
        ContentHash(sha256(file))
    }
}

/// A file with its name, which decides what a system does with it: the same bytes are a note as
/// `todo.txt` and a program as `todo.sh`.
#[derive(Clone, PartialEq, Eq)]
pub struct File {
    name: String,
    contents: ContentHash,
}

impl File {
    /// `name` has to be as [`clean_file_name`] leaves it, which is how the server keeps it. Any
    /// other is refused, so none can lead to another folder or hide a part of itself.
    pub fn new(name: &str, contents: ContentHash) -> Result<File, Malformed> {
        if clean_file_name(name) != name {
            return Err(Malformed::UncleanFileName);
        }
        Ok(File {
            name: name.to_owned(),
            contents,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn contents(&self) -> ContentHash {
        self.contents
    }

    /// What orders and messages name it by. The name comes last, so nothing has to say how
    /// long it is.
    pub fn hash(&self) -> FileHash {
        let (contents, name) = (self.contents.as_bytes().as_slice(), self.name.as_bytes());
        FileHash(sha256(
            &[b"yapp/agent-file/1\0".as_slice(), contents, name].concat(),
        ))
    }
}

/// Without the name, so that it stays out of logs.
impl std::fmt::Debug for File {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "File({:?})", self.contents)
    }
}

impl SaidHash {
    pub(crate) fn of(signed: &[u8]) -> SaidHash {
        SaidHash(sha256(signed))
    }
}

impl ServerFingerprint {
    /// `address` may be written in any way that `yapp-server-address` reads. What's hashed is
    /// that crate's one spelling of it, such as `https://chat.example.org/`: the scheme, the host
    /// in small letters, a port that isn't the usual one, and a slash. A path isn't part of it.
    pub fn of_address(address: &str) -> Result<ServerFingerprint, BadAddress> {
        let address = yapp_server_address::read(address).map_err(|_| BadAddress)?;
        let address = address.as_str().as_bytes();
        Ok(ServerFingerprint(sha256(
            &[b"yapp/server-address/1\0".as_slice(), address].concat(),
        )))
    }
}

/// Whom something is for or from, and where: the agent and its key, the server, the workspace,
/// the channel, the thread and the message. An order is good in one such place only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Where {
    /// The agent's account.
    pub agent: UserId,
    /// Its key. The app takes it from what it kept when the agent was connected, never from
    /// the server when it sends: else a server could swap the agent behind the name.
    pub agent_key: AgentKeyFingerprint,
    pub server: ServerFingerprint,
    pub workspace: WorkspaceId,
    pub channel: ChannelId,
    /// The message whose thread it's in, if it's in one.
    pub thread: Option<MessageId>,
    /// The id that the sender's program gave the message.
    pub message: ClientMessageId,
}

impl Where {
    pub(crate) fn write(&self, to: &mut Writer) {
        to.id(self.agent.as_uuid());
        to.raw(self.agent_key.as_bytes());
        to.raw(self.server.as_bytes());
        to.id(self.workspace.as_uuid());
        to.id(self.channel.as_uuid());
        let thread = self.thread.map(|id| id.as_uuid());
        to.optional(thread.as_ref().map(|id| id.as_bytes().as_slice()));
        to.id(self.message.as_uuid());
    }

    pub(crate) fn read(from: &mut Reader<'_>) -> Result<Where, Malformed> {
        Ok(Where {
            agent: UserId::from_uuid(from.id()?),
            agent_key: AgentKeyFingerprint::from_bytes(from.raw()?),
            server: ServerFingerprint::from_bytes(from.raw()?),
            workspace: WorkspaceId::from_uuid(from.id()?),
            channel: ChannelId::from_uuid(from.id()?),
            thread: from.optional(|from| from.id().map(MessageId::from_uuid))?,
            message: ClientMessageId::from_uuid(from.id()?),
        })
    }
}
