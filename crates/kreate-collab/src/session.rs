//! A participant, whole: the connection, the replica and who else is there,
//! driven by the application once a frame.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use kreate_scene::{Changes, Document};

use crate::client::{Connection, Incoming};
use crate::relay::{Relay, RelayConfig};
use crate::replica::Replica;
use crate::wire::{Frame, Msg, Peer, Presence, Role};

/// How often one's own edits go out while they are being made: a drag is
/// seen moving, without a patch per frame.
const SEND_EVERY: Duration = Duration::from_millis(50);
/// How often where one is looking goes out.
const LOOK_EVERY: Duration = Duration::from_millis(100);
/// Initial delay before attempting an automatic reconnect after a drop.
const RECONNECT_INITIAL: Duration = Duration::from_secs(1);
/// Maximum exponential-backoff delay between reconnect attempts.
const RECONNECT_MAX: Duration = Duration::from_secs(15);

/// Something the application may want to tell the person.
#[derive(Clone, Debug, PartialEq)]
pub enum SessionEvent {
    /// In, as participant `site`.
    Connected {
        site: u16,
    },
    /// The scene was replaced by the session's: history no longer applies.
    SceneReplaced,
    /// The session's scene was put in again whole — after the line dropped
    /// and came back, or an edit the session turned down — with what was
    /// done here meanwhile kept. History no longer applies, but it is still
    /// the same scene.
    Resynced,
    /// Someone else's edit changed the scene: these datablocks, all of a
    /// turn's edits together.
    Changed(Changes),
    Joined(Peer),
    Left(Peer),
    /// The connection dropped unexpectedly and the session is retrying.
    Reconnecting {
        reason: String,
        retry_in_secs: u64,
    },
    /// The relay would not let us in, or the line went permanently.
    Closed(String),
}

#[derive(Clone, Debug, PartialEq)]
enum State {
    Knocking,
    AwaitingScene,
    Live,
    Reconnecting,
    Closed,
}

/// A shared-editing session as one participant sees it.
pub struct Session {
    conn: Connection,
    /// The relay this participant is hosting, if it is.
    relay: Option<Relay>,
    replica: Option<Replica>,
    state: State,
    /// Where the relay is, as typed or as hosted.
    pub address: String,
    connect_addr: String,
    room: String,
    key: String,
    pub name: String,
    pub color: [u8; 3],
    pub role: Role,
    pub peers: BTreeMap<u16, Peer>,
    pub looks: HashMap<u16, Presence>,
    /// Who is editing the inside of what: object identity → participant.
    pub locks: BTreeMap<u64, u16>,
    last_send: Instant,
    last_look: Option<(Presence, Instant)>,
    auto_reconnect: bool,
    reconnect_at: Option<Instant>,
    reconnect_backoff: Duration,
    reconnect_initial: Duration,
    /// A reconnect under way, on its own thread: a relay that cannot be
    /// reached takes seconds to say so, and the window would stand still.
    connecting: Option<Receiver<io::Result<Connection>>>,
    /// The scene as it was agreed when the line dropped, until the session's
    /// comes back: what differs from it was done here in between.
    before_drop: Option<Replica>,
    /// What arrives is left waiting. See [`Session::hold`].
    held: bool,
}

impl Session {
    /// Hosts a session on this machine at `port` and joins it.
    ///
    /// The scene open here becomes the session's.
    pub fn host(port: u16, name: &str, key: &str) -> io::Result<Self> {
        let relay = Relay::start(
            &format!("0.0.0.0:{port}"),
            RelayConfig {
                key: key.into(),
                ..Default::default()
            },
        )?;
        let local = format!("127.0.0.1:{}", relay.addr().port());
        let mut session = Self::join(&local, name, key)?;
        session.address = format!("{}:{}", lan_address(), relay.addr().port());
        session.relay = Some(relay);
        session.auto_reconnect = false;
        Ok(session)
    }

    /// Joins the session at `address`. Its scene replaces the one open here.
    pub fn join(address: &str, name: &str, key: &str) -> io::Result<Self> {
        let address = if address.starts_with("tls://") || address.contains(':') {
            address.to_string()
        } else {
            format!("{address}:{}", crate::wire::DEFAULT_PORT)
        };
        let conn = Connection::open(&address, name, "main", key)?;
        Ok(Self {
            conn,
            relay: None,
            replica: None,
            state: State::Knocking,
            connect_addr: address.clone(),
            address,
            room: "main".into(),
            key: key.into(),
            name: name.into(),
            color: [255, 255, 255],
            role: Role::Editor,
            peers: BTreeMap::new(),
            looks: HashMap::new(),
            locks: BTreeMap::new(),
            last_send: Instant::now(),
            last_look: None,
            auto_reconnect: true,
            reconnect_at: None,
            reconnect_backoff: RECONNECT_INITIAL,
            reconnect_initial: RECONNECT_INITIAL,
            connecting: None,
            before_drop: None,
            held: false,
        })
    }

    /// Overrides the initial reconnect backoff (for tests).
    pub fn set_reconnect_backoff(&mut self, initial: Duration) {
        self.reconnect_initial = initial;
        self.reconnect_backoff = initial;
    }

    pub fn is_hosting(&self) -> bool {
        self.relay.is_some()
    }

    pub fn is_live(&self) -> bool {
        self.state == State::Live
    }

    pub fn is_reconnecting(&self) -> bool {
        self.state == State::Reconnecting
    }

    pub fn is_closed(&self) -> bool {
        self.state == State::Closed
    }

    /// This participant's number, once in.
    pub fn site(&self) -> Option<u16> {
        self.replica.as_ref().map(|r| r.site())
    }

    /// Patches not yet taken by the relay.
    pub fn waiting(&self) -> usize {
        self.replica.as_ref().map_or(0, |r| r.waiting())
    }

    /// While `held`, what others send waits on the line, in order.
    ///
    /// For an interactive drag: it holds the scene as it was when it began
    /// and puts that back on every move. An edit taken in under it was turned
    /// back by the next move, and that then went out as this participant's
    /// own change — undoing it for everyone.
    pub fn hold(&mut self, held: bool) {
        self.held = held;
    }

    /// Starts a due reconnect on a thread, and takes the line it opened.
    fn reconnect(&mut self) {
        let opened = match &self.connecting {
            None => {
                if self.reconnect_at.is_none_or(|due| Instant::now() < due) {
                    return;
                }
                let (tx, rx) = mpsc::channel();
                let (addr, name) = (self.connect_addr.clone(), self.name.clone());
                let (room, key) = (self.room.clone(), self.key.clone());
                let spawned = std::thread::Builder::new()
                    .name("kreate-collab-connect".into())
                    .spawn(move || {
                        let _ = tx.send(Connection::open(&addr, &name, &room, &key));
                    });
                if spawned.is_ok() {
                    self.connecting = Some(rx);
                }
                return;
            }
            Some(rx) => match rx.try_recv() {
                Ok(opened) => opened,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Err(io::Error::other("connect failed")),
            },
        };
        self.connecting = None;
        match opened {
            Ok(conn) => {
                self.conn = conn;
                self.state = State::Knocking;
                self.reconnect_at = None;
                self.peers.clear();
                self.looks.clear();
                self.locks.clear();
            }
            Err(_) => {
                let next = (self.reconnect_backoff * 2).min(RECONNECT_MAX);
                self.reconnect_backoff = next;
                self.reconnect_at = Some(Instant::now() + next);
            }
        }
    }

    /// Once a frame: sends what changed here, takes in what changed
    /// elsewhere, and says where this participant is looking.
    pub fn tick(&mut self, doc: &mut Document, look: Option<Presence>) -> Vec<SessionEvent> {
        let mut events = Vec::new();
        if self.state == State::Reconnecting {
            self.reconnect();
            return events;
        }

        let arrived = if self.held {
            Vec::new()
        } else {
            self.conn.poll()
        };
        let remote_edit = arrived
            .iter()
            .any(|i| matches!(i, Incoming::Frame(f) if matches!(f.msg, Msg::Applied { .. })));

        // Ours first, always before theirs land: see `Replica::incoming`.
        if self.state == State::Live && (remote_edit || self.last_send.elapsed() >= SEND_EVERY) {
            self.flush(doc);
        }

        for item in arrived {
            match item {
                Incoming::Frame(frame) => self.take(frame, doc, &mut events),
                Incoming::Closed(reason) => {
                    if self.state != State::Closed && self.state != State::Reconnecting {
                        if self.auto_reconnect && !self.is_hosting() && self.state == State::Live {
                            let delay = self.reconnect_backoff;
                            self.reconnect_backoff = (delay * 2).min(RECONNECT_MAX);
                            self.reconnect_at = Some(Instant::now() + delay);
                            self.state = State::Reconnecting;
                            self.before_drop = self.replica.take();
                            events.push(SessionEvent::Reconnecting {
                                reason,
                                retry_in_secs: delay.as_secs().max(1),
                            });
                        } else {
                            self.state = State::Closed;
                            events.push(SessionEvent::Closed(reason));
                        }
                    }
                }
            }
        }

        if self.state == State::Live {
            if let Some(look) = look {
                let due = match &self.last_look {
                    Some((last, at)) => *last != look && at.elapsed() >= LOOK_EVERY,
                    None => true,
                };
                if due {
                    self.conn.send(Frame::new(Msg::Look(look.clone())));
                    self.last_look = Some((look, Instant::now()));
                }
            }
        }
        events
    }

    /// Sends whatever changed here now, without waiting for the next turn.
    pub fn flush(&mut self, doc: &Document) {
        if self.state != State::Live || self.role == Role::Viewer {
            return;
        }
        if let Some(replica) = &mut self.replica {
            if let Some(bytes) = replica.outgoing(doc) {
                self.conn.send(Frame::with_body(Msg::Patch, bytes));
            }
        }
        self.last_send = Instant::now();
    }

    /// Takes what `doc` is now as agreed without sending it. See
    /// [`Replica::absorb`].
    pub fn absorb(&mut self, doc: &Document) {
        if let Some(replica) = &mut self.replica {
            replica.absorb(doc);
        }
    }

    /// After an undo or redo here: keeps everyone else's edits. See
    /// [`Replica::keep_others`].
    pub fn after_undo(&mut self, doc: &mut Document) {
        if let Some(replica) = &mut self.replica {
            replica.keep_others(doc);
        }
    }

    /// Asks to edit the inside of `uid` alone.
    pub fn lock(&mut self, uid: u64) {
        if self.role == Role::Editor {
            self.conn.send(Frame::new(Msg::Lock { uid }));
        }
    }

    pub fn unlock(&mut self, uid: u64) {
        self.conn.send(Frame::new(Msg::Unlock { uid }));
    }

    /// Who else is editing the inside of `uid`, if anyone.
    pub fn held_by_other(&self, uid: u64) -> Option<&Peer> {
        let site = *self.locks.get(&uid)?;
        if Some(site) == self.site() {
            return None;
        }
        self.peers.get(&site)
    }

    fn take(&mut self, frame: Frame, doc: &mut Document, events: &mut Vec<SessionEvent>) {
        match frame.msg {
            Msg::Welcome {
                site,
                color,
                peers,
                seeded,
                role,
            } => {
                self.color = color;
                self.role = role;
                self.reconnect_backoff = self.reconnect_initial;
                self.peers = peers.into_iter().map(|p| (p.site, p)).collect();
                let mut replica = Replica::new(doc, site);
                if seeded || role == Role::Viewer {
                    self.state = State::AwaitingScene;
                } else {
                    self.before_drop = None;
                    if let Some(bytes) = replica.seed(doc) {
                        self.conn.send(Frame::with_body(Msg::Patch, bytes));
                    }
                    self.state = State::Live;
                }
                self.replica = Some(replica);
                events.push(SessionEvent::Connected { site });
            }
            Msg::Snapshot { .. } => {
                if let Some(replica) = &mut self.replica {
                    // What was done here while the line was down, to be put
                    // on top of the session's scene and sent on.
                    let before = self.before_drop.take();
                    let again = before.is_some() || self.state == State::Live;
                    let mine = before
                        .filter(|_| self.role == Role::Editor)
                        .map(|old| (old.unsent(doc), doc.clone()));
                    match replica.adopt_snapshot(doc, &frame.body) {
                        Ok(()) => {
                            if let Some((changes, from)) = mine {
                                replica.put_on_top(doc, &from, changes);
                            }
                            self.state = State::Live;
                            events.push(if again {
                                SessionEvent::Resynced
                            } else {
                                SessionEvent::SceneReplaced
                            });
                        }
                        Err(e) => {
                            self.auto_reconnect = false;
                            self.state = State::Closed;
                            events.push(SessionEvent::Closed(e.to_string()));
                        }
                    }
                }
            }
            // Before the scene has come there is nothing to apply an edit to,
            // and the scene that comes has it in.
            Msg::Applied { .. } if self.state == State::AwaitingScene => {}
            Msg::Applied { from, .. } => {
                if let Some(replica) = &mut self.replica {
                    match replica.incoming(doc, from, &frame.body) {
                        Ok(Some(changes)) => match events.last_mut() {
                            Some(SessionEvent::Changed(all)) => {
                                all.changed.extend(changes.changed);
                                all.removed.extend(changes.removed);
                                all.settings |= changes.settings;
                            }
                            _ => events.push(SessionEvent::Changed(changes)),
                        },
                        Ok(None) => {}
                        // An edit everyone else has and this copy cannot
                        // read: passed over, this copy would be out of step
                        // with the session from here on, with nothing to say
                        // so. Ended instead, to be joined again.
                        Err(e) => {
                            self.auto_reconnect = false;
                            self.state = State::Closed;
                            events.push(SessionEvent::Closed(format!(
                                "an edit from the session could not be read ({e}); join again"
                            )));
                        }
                    }
                }
            }
            Msg::Ack { .. } => {
                if let Some(replica) = &mut self.replica {
                    replica.ack();
                }
            }
            Msg::Joined(peer) => {
                self.peers.insert(peer.site, peer.clone());
                events.push(SessionEvent::Joined(peer));
            }
            Msg::Left { site } => {
                self.looks.remove(&site);
                if let Some(peer) = self.peers.remove(&site) {
                    events.push(SessionEvent::Left(peer));
                }
            }
            Msg::Seen { site, presence } => {
                self.looks.insert(site, presence);
            }
            Msg::Locks { held } => {
                self.locks = held.into_iter().collect();
            }
            Msg::Refused { reason } => {
                self.auto_reconnect = false;
                self.state = State::Closed;
                events.push(SessionEvent::Closed(reason));
            }
            _ => {}
        }
    }
}

/// This machine's address on the local network, for telling others where to
/// join: the interface a packet to the outside would leave by. Nothing is
/// sent; connecting a UDP socket only picks a route.
pub fn lan_address() -> String {
    std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| {
            s.connect("192.0.2.1:9")?;
            s.local_addr()
        })
        .map(|a| a.ip().to_string())
        .unwrap_or_else(|_| "127.0.0.1".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settle(sessions: &mut [(&mut Session, &mut Document)]) {
        for _ in 0..100 {
            for (s, d) in sessions.iter_mut() {
                s.tick(d, None);
                s.flush(d);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn two_people_edit_one_scene_over_the_network() {
        let mut a = Document::new();
        a.add_mesh_object("Cube", kreate_mesh::primitives::cube(2.0));
        let mut host = Session::host(0, "A", "secret").unwrap();
        let port = host.relay.as_ref().unwrap().addr().port();
        let mut b = Document::new();
        b.add_mesh_object("Lost", kreate_mesh::primitives::cube(1.0));
        // Give the host's seed time to land before B knocks.
        settle(&mut [(&mut host, &mut a)]);
        let mut guest = Session::join(&format!("127.0.0.1:{port}"), "B", "secret").unwrap();
        settle(&mut [(&mut host, &mut a), (&mut guest, &mut b)]);
        assert!(guest.is_live());
        assert_eq!(b.object_count(), 1, "B's scene is the session's");
        assert_eq!(b.objects().next().unwrap().1.name, "Cube");
        assert_eq!(host.peers.len(), 1);

        b.add_mesh_object("FromB", kreate_mesh::primitives::cube(1.0));
        let cube = a.objects().next().unwrap().0;
        a.object_mut(cube).unwrap().transform.translation.z = 2.0;
        settle(&mut [(&mut host, &mut a), (&mut guest, &mut b)]);
        for doc in [&a, &b] {
            assert_eq!(doc.object_count(), 2);
            let cube = doc.objects().find(|(_, o)| o.name == "Cube").unwrap().1;
            assert_eq!(cube.transform.translation.z, 2.0);
        }
        assert_eq!(host.waiting(), 0);
        assert_eq!(guest.waiting(), 0);
    }

    #[test]
    fn the_wrong_key_is_turned_away() {
        let mut a = Document::new();
        let mut host = Session::host(0, "A", "right").unwrap();
        let port = host.relay.as_ref().unwrap().addr().port();
        let mut b = Document::new();
        let mut guest = Session::join(&format!("127.0.0.1:{port}"), "B", "wrong").unwrap();
        let mut closed = false;
        for _ in 0..100 {
            host.tick(&mut a, None);
            closed |= guest
                .tick(&mut b, None)
                .iter()
                .any(|e| matches!(e, SessionEvent::Closed(_)));
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(closed);
        assert!(!guest.is_live());
        assert!(guest.is_closed());
    }

    #[test]
    fn locks_and_looks_reach_the_others() {
        let mut a = Document::new();
        let mut host = Session::host(0, "A", "").unwrap();
        let port = host.relay.as_ref().unwrap().addr().port();
        let mut b = Document::new();
        settle(&mut [(&mut host, &mut a)]);
        let mut guest = Session::join(&format!("127.0.0.1:{port}"), "B", "").unwrap();
        settle(&mut [(&mut host, &mut a), (&mut guest, &mut b)]);
        host.lock(42);
        let look = Presence {
            eye: [1.0, 2.0, 3.0],
            ..Default::default()
        };
        for _ in 0..50 {
            host.tick(&mut a, Some(look.clone()));
            guest.tick(&mut b, None);
            std::thread::sleep(Duration::from_millis(10));
        }
        let host_site = host.site().unwrap();
        assert_eq!(guest.held_by_other(42).map(|p| p.site), Some(host_site));
        assert_eq!(host.held_by_other(42), None, "one's own lock");
        assert_eq!(guest.looks.get(&host_site).map(|l| l.eye), Some(look.eye));
    }

    #[test]
    fn session_reconnects_after_relay_restart() {
        let dir = std::env::temp_dir().join(format!(
            "kreate-reconnect-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let relay = Relay::start(
            "127.0.0.1:0",
            RelayConfig {
                state_dir: Some(dir.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        let addr = relay.addr();
        let at = format!("127.0.0.1:{}", addr.port());

        let mut doc = Document::new();
        doc.add_mesh_object("Survivor", kreate_mesh::primitives::cube(2.0));
        let mut client = Session::join(&at, "Client", "").unwrap();
        client.set_reconnect_backoff(Duration::from_millis(40));
        settle(&mut [(&mut client, &mut doc)]);
        assert!(client.is_live());

        // Drop the relay: client should enter Reconnecting, not Closed.
        drop(relay);
        let mut saw_reconnecting = false;
        for _ in 0..50 {
            for ev in client.tick(&mut doc, None) {
                if matches!(ev, SessionEvent::Reconnecting { .. }) {
                    saw_reconnecting = true;
                }
            }
            if saw_reconnecting {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(saw_reconnecting, "expected automatic reconnect attempt");
        assert!(client.is_reconnecting());

        // Bring the relay back on the same port with persisted state.
        let _relay2 = Relay::start(
            &at,
            RelayConfig {
                state_dir: Some(dir.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        for _ in 0..100 {
            client.tick(&mut doc, None);
            if client.is_live() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            client.is_live(),
            "client should recover after relay restarts"
        );
        assert_eq!(doc.object_count(), 1);
        assert_eq!(doc.objects().next().unwrap().1.name, "Survivor");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn work_done_while_the_line_was_down_is_kept_and_sent() {
        let dir = std::env::temp_dir().join(format!("kreate-offline-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let config = || RelayConfig {
            state_dir: Some(dir.clone()),
            ..Default::default()
        };
        let relay = Relay::start("127.0.0.1:0", config()).unwrap();
        let at = format!("127.0.0.1:{}", relay.addr().port());
        let mut doc = Document::new();
        doc.add_mesh_object("Survivor", kreate_mesh::primitives::cube(2.0));
        let mut client = Session::join(&at, "Client", "").unwrap();
        client.set_reconnect_backoff(Duration::from_millis(40));
        settle(&mut [(&mut client, &mut doc)]);
        assert!(client.is_live());
        drop(relay);
        for _ in 0..200 {
            client.tick(&mut doc, None);
            if client.is_reconnecting() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(client.is_reconnecting());

        // Off the line: one moved, one made.
        let survivor = doc.objects().next().unwrap().0;
        doc.object_mut(survivor).unwrap().transform.translation.z = 3.0;
        doc.add_mesh_object("Offline", kreate_mesh::primitives::cube(1.0));

        let _relay = Relay::start(&at, config()).unwrap();
        let mut events = Vec::new();
        for _ in 0..300 {
            events.extend(client.tick(&mut doc, None));
            if client.is_live() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(events.contains(&SessionEvent::Resynced), "{events:?}");
        let mut other = Document::new();
        let mut guest = Session::join(&at, "Guest", "").unwrap();
        settle(&mut [(&mut client, &mut doc), (&mut guest, &mut other)]);
        for d in [&doc, &other] {
            assert_eq!(d.object_count(), 2);
            let (id, o) = d.objects().find(|(_, o)| o.name == "Survivor").unwrap();
            assert_eq!(o.transform.translation.z, 3.0);
            assert!(d.object(id).unwrap().mesh().is_some());
            let (_, made) = d.objects().find(|(_, o)| o.name == "Offline").unwrap();
            assert!(d.mesh(made.mesh().unwrap()).is_some(), "with its mesh");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_arrives_during_a_drag_waits_for_its_end() {
        let mut a = Document::new();
        a.add_mesh_object("Cube", kreate_mesh::primitives::cube(2.0));
        let mut host = Session::host(0, "A", "").unwrap();
        let port = host.relay.as_ref().unwrap().addr().port();
        settle(&mut [(&mut host, &mut a)]);
        let mut b = Document::new();
        let mut guest = Session::join(&format!("127.0.0.1:{port}"), "B", "").unwrap();
        settle(&mut [(&mut host, &mut a), (&mut guest, &mut b)]);

        host.hold(true);
        let before = a.clone();
        b.add_mesh_object("FromB", kreate_mesh::primitives::cube(1.0));
        settle(&mut [(&mut host, &mut a), (&mut guest, &mut b)]);
        assert_eq!(a.object_count(), 1, "not under the drag");
        // The drag's next move puts back what was there when it began.
        a.adopt(before);
        settle(&mut [(&mut host, &mut a), (&mut guest, &mut b)]);
        host.hold(false);
        settle(&mut [(&mut host, &mut a), (&mut guest, &mut b)]);
        assert_eq!((a.object_count(), b.object_count()), (2, 2));
    }

    #[test]
    fn someone_joining_while_edits_go_on_ends_with_the_same_scene() {
        let mut a = Document::new();
        for i in 0..40 {
            a.add_mesh_object(format!("Cube{i}"), kreate_mesh::primitives::cube(2.0));
        }
        let mut host = Session::host(0, "A", "").unwrap();
        let port = host.relay.as_ref().unwrap().addr().port();
        settle(&mut [(&mut host, &mut a)]);
        let mut b = Document::new();
        let mut guest = Session::join(&format!("127.0.0.1:{port}"), "B", "").unwrap();
        let moved = a.objects().next().unwrap().0;
        for i in 1..=200 {
            a.object_mut(moved).unwrap().transform.translation.x = f64::from(i);
            host.flush(&a);
            host.tick(&mut a, None);
            guest.tick(&mut b, None);
        }
        settle(&mut [(&mut host, &mut a), (&mut guest, &mut b)]);
        assert!(guest.is_live());
        let uid = a.object_uid(moved).unwrap();
        let there = b.object(b.object_by_uid(uid).unwrap()).unwrap();
        assert_eq!(there.transform.translation.x, 200.0);
    }
}
