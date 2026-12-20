use std::collections::HashMap;

use serde_json::{json, Value};

pub type ClientId = u64;

#[derive(Debug, Clone)]
pub(crate) enum ReqKind {
    Normal,
    GetTargets,
    CreateTarget,
    AttachToTarget { target_id: String },
}

#[derive(Debug, Clone)]
pub(crate) struct PendingReq {
    client_id: ClientId,
    client_req_id: u64,
    kind: ReqKind,
}

#[derive(Debug, PartialEq)]
pub(crate) enum MuxAction {
    ToChrome(Value),
    ToClient(ClientId, Value),
}

pub(crate) struct HostMux {
    next_chrome_id: u64,
    connected_clients: HashMap<ClientId, ()>,
    pending_reqs: HashMap<u64, PendingReq>,
    target_owner: HashMap<String, ClientId>,
    pub(crate) session_owner: HashMap<String, ClientId>,
    session_to_target: HashMap<String, String>,
    buffered_target_events: HashMap<String, Vec<Value>>,
    pub(crate) has_ever_had_client: bool,
}

impl HostMux {
    pub(crate) fn new() -> Self {
        Self {
            next_chrome_id: 1,
            connected_clients: HashMap::new(),
            pending_reqs: HashMap::new(),
            target_owner: HashMap::new(),
            session_owner: HashMap::new(),
            session_to_target: HashMap::new(),
            buffered_target_events: HashMap::new(),
            has_ever_had_client: false,
        }
    }

    pub(crate) fn alloc_chrome_id(&mut self) -> u64 {
        let id = self.next_chrome_id;
        self.next_chrome_id += 1;
        id
    }

    pub(crate) fn client_owns_any_target(&self, client_id: ClientId) -> bool {
        self.target_owner.values().any(|&owner| owner == client_id)
    }

    pub(crate) fn has_pending_create_target(&self) -> bool {
        self.pending_reqs
            .values()
            .any(|req| matches!(req.kind, ReqKind::CreateTarget))
    }

    pub(crate) fn on_client_connected(&mut self, client_id: ClientId) {
        self.connected_clients.insert(client_id, ());
        self.has_ever_had_client = true;
    }

    pub(crate) fn on_client_disconnected(&mut self, client_id: ClientId) -> Vec<MuxAction> {
        self.connected_clients.remove(&client_id);
        let owned_targets: Vec<String> = self
            .target_owner
            .iter()
            .filter(|&(_, &owner)| owner == client_id)
            .map(|(tid, _)| tid.clone())
            .collect();
        for tid in &owned_targets {
            self.target_owner.remove(tid);
        }
        self.session_owner
            .retain(|_, &mut owner| owner != client_id);
        self.session_to_target
            .retain(|sid, _| self.session_owner.contains_key(sid));

        if self.connected_clients.is_empty() {
            return Vec::new();
        }
        owned_targets
            .into_iter()
            .map(|tid| {
                let id = self.alloc_chrome_id();
                MuxAction::ToChrome(json!({
                    "id": id,
                    "method": "Target.closeTarget",
                    "params": { "targetId": tid },
                }))
            })
            .collect()
    }

    pub(crate) fn on_client_msg(&mut self, client_id: ClientId, mut msg: Value) -> Vec<MuxAction> {
        let client_req_id = msg.get("id").and_then(|v| v.as_u64());
        let method = msg
            .get("method")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        if matches!(
            method.as_str(),
            "Target.setDiscoverTargets" | "Browser.close"
        ) {
            if let Some(req_id) = client_req_id {
                return vec![MuxAction::ToClient(
                    client_id,
                    json!({ "id": req_id, "result": {} }),
                )];
            }
            return Vec::new();
        }

        let kind = match method.as_str() {
            "Target.getTargets" => ReqKind::GetTargets,
            "Target.createTarget" => {
                if !self.client_owns_any_target(client_id) {
                    if let Some(params) = msg.get_mut("params").and_then(|v| v.as_object_mut()) {
                        params
                            .entry("newWindow".to_string())
                            .or_insert_with(|| Value::Bool(true));
                    }
                }
                ReqKind::CreateTarget
            }
            "Target.attachToTarget" => {
                let target_id = msg
                    .pointer("/params/targetId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                ReqKind::AttachToTarget { target_id }
            }
            _ => ReqKind::Normal,
        };

        if let Some(req_id) = client_req_id {
            let chrome_id = self.alloc_chrome_id();
            msg["id"] = json!(chrome_id);
            self.pending_reqs.insert(
                chrome_id,
                PendingReq {
                    client_id,
                    client_req_id: req_id,
                    kind,
                },
            );
        }

        vec![MuxAction::ToChrome(msg)]
    }

    pub(crate) fn on_chrome_msg(&mut self, mut msg: Value) -> Vec<MuxAction> {
        if let Some(chrome_id) = msg.get("id").and_then(|v| v.as_u64()) {
            return self.handle_chrome_response(chrome_id, msg);
        }
        if let Some(sid) = msg.get("sessionId").and_then(|v| v.as_str()) {
            if let Some(&client_id) = self.session_owner.get(sid) {
                return vec![MuxAction::ToClient(client_id, msg)];
            }
            return Vec::new();
        }
        let method = msg
            .get("method")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        match method.as_str() {
            "Target.targetCreated" => self.handle_target_created(msg),
            "Target.targetInfoChanged" => self.handle_target_info_changed(msg),
            "Target.targetDestroyed" => self.handle_target_destroyed(msg),
            _ => {
                // Ignore global browser events without a session/target owner.
                let _ = &mut msg;
                Vec::new()
            }
        }
    }

    pub(crate) fn reply_to_client(
        &self,
        client_id: ClientId,
        req_id: u64,
        mut msg: Value,
    ) -> Vec<MuxAction> {
        msg["id"] = json!(req_id);
        vec![MuxAction::ToClient(client_id, msg)]
    }

    pub(crate) fn handle_get_targets_response(
        &mut self,
        req: PendingReq,
        mut msg: Value,
    ) -> Vec<MuxAction> {
        let can_claim_unowned = !self.client_owns_any_target(req.client_id);
        if let Some(infos) = msg
            .pointer_mut("/result/targetInfos")
            .and_then(|v| v.as_array_mut())
        {
            let mut filtered = Vec::with_capacity(infos.len());
            for info in infos.drain(..) {
                let is_page = info.get("type").and_then(|v| v.as_str()) == Some("page");
                let tid = info
                    .get("targetId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if !is_page || tid.is_empty() {
                    continue;
                }
                match self.target_owner.get(&tid).copied() {
                    Some(owner) if owner == req.client_id => filtered.push(info),
                    Some(_) => {}
                    None if can_claim_unowned => {
                        self.target_owner.insert(tid, req.client_id);
                        filtered.push(info);
                    }
                    None => {}
                }
            }
            *infos = filtered;
        }
        self.reply_to_client(req.client_id, req.client_req_id, msg)
    }

    pub(crate) fn handle_create_target_response(
        &mut self,
        req: PendingReq,
        client_connected: bool,
        mut msg: Value,
    ) -> Vec<MuxAction> {
        let tid = msg
            .pointer("/result/targetId")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        if !client_connected {
            let Some(tid) = tid else {
                return Vec::new();
            };
            self.buffered_target_events.remove(&tid);
            let id = self.alloc_chrome_id();
            return vec![MuxAction::ToChrome(json!({
                "id": id,
                "method": "Target.closeTarget",
                "params": { "targetId": tid },
            }))];
        }
        msg["id"] = json!(req.client_req_id);
        let mut actions = vec![MuxAction::ToClient(req.client_id, msg)];
        if let Some(tid) = tid {
            self.target_owner.insert(tid.clone(), req.client_id);
            if let Some(buffered) = self.buffered_target_events.remove(&tid) {
                for ev in buffered {
                    actions.push(MuxAction::ToClient(req.client_id, ev));
                }
            }
        }
        actions
    }

    pub(crate) fn handle_attach_response(
        &mut self,
        req: PendingReq,
        target_id: String,
        msg: Value,
    ) -> Vec<MuxAction> {
        if let Some(sid) = msg.pointer("/result/sessionId").and_then(|v| v.as_str()) {
            self.session_owner.insert(sid.to_string(), req.client_id);
            self.session_to_target.insert(sid.to_string(), target_id);
        }
        self.reply_to_client(req.client_id, req.client_req_id, msg)
    }

    pub(crate) fn handle_chrome_response(&mut self, chrome_id: u64, msg: Value) -> Vec<MuxAction> {
        let Some(req) = self.pending_reqs.remove(&chrome_id) else {
            return Vec::new();
        };
        let client_connected = self.connected_clients.contains_key(&req.client_id);
        if let ReqKind::CreateTarget = req.kind {
            return self.handle_create_target_response(req, client_connected, msg);
        }
        if !client_connected {
            return Vec::new();
        }
        match req.kind {
            ReqKind::GetTargets => self.handle_get_targets_response(req, msg),
            ReqKind::AttachToTarget { target_id } => self.handle_attach_response(
                PendingReq {
                    kind: ReqKind::Normal,
                    ..req
                },
                target_id,
                msg,
            ),
            ReqKind::Normal => self.reply_to_client(req.client_id, req.client_req_id, msg),
            ReqKind::CreateTarget => unreachable!(),
        }
    }

    pub(crate) fn handle_target_created(&mut self, msg: Value) -> Vec<MuxAction> {
        let Some(info) = msg.pointer("/params/targetInfo") else {
            return Vec::new();
        };
        if info.get("type").and_then(|v| v.as_str()) != Some("page") {
            return Vec::new();
        }
        let Some(tid) = info.get("targetId").and_then(|v| v.as_str()) else {
            return Vec::new();
        };

        if let Some(&owner) = self.target_owner.get(tid) {
            return vec![MuxAction::ToClient(owner, msg)];
        }
        if let Some(opener) = info.get("openerId").and_then(|v| v.as_str()) {
            if let Some(&owner) = self.target_owner.get(opener) {
                self.target_owner.insert(tid.to_string(), owner);
                return vec![MuxAction::ToClient(owner, msg)];
            }
        }
        if self.has_pending_create_target() {
            self.buffered_target_events
                .entry(tid.to_string())
                .or_default()
                .push(msg);
        }
        Vec::new()
    }

    pub(crate) fn handle_target_info_changed(&mut self, msg: Value) -> Vec<MuxAction> {
        let Some(tid) = msg
            .pointer("/params/targetInfo/targetId")
            .and_then(|v| v.as_str())
        else {
            return Vec::new();
        };
        if let Some(&owner) = self.target_owner.get(tid) {
            return vec![MuxAction::ToClient(owner, msg)];
        }
        if let Some(buf) = self.buffered_target_events.get_mut(tid) {
            buf.push(msg);
        }
        Vec::new()
    }

    pub(crate) fn handle_target_destroyed(&mut self, msg: Value) -> Vec<MuxAction> {
        let Some(tid) = msg.pointer("/params/targetId").and_then(|v| v.as_str()) else {
            return Vec::new();
        };
        self.buffered_target_events.remove(tid);
        self.session_to_target.retain(|sid, t| {
            if t == tid {
                self.session_owner.remove(sid);
                false
            } else {
                true
            }
        });
        if let Some(owner) = self.target_owner.remove(tid) {
            return vec![MuxAction::ToClient(owner, msg)];
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_ids_and_intercepts_discover_and_browser_close() {
        let mut mux = HostMux::new();
        mux.on_client_connected(1);
        mux.on_client_connected(2);

        let a1 = mux.on_client_msg(
            1,
            json!({ "id": 10, "method": "Target.setDiscoverTargets", "params": { "discover": true } }),
        );
        assert_eq!(
            a1,
            vec![MuxAction::ToClient(1, json!({ "id": 10, "result": {} }))]
        );

        let a2 = mux.on_client_msg(
            2,
            json!({ "id": 5, "method": "Browser.close", "params": {} }),
        );
        assert_eq!(
            a2,
            vec![MuxAction::ToClient(2, json!({ "id": 5, "result": {} }))]
        );

        let fwd = mux.on_client_msg(
            1,
            json!({ "id": 7, "method": "Browser.getVersion", "params": {} }),
        );
        assert_eq!(fwd.len(), 1);
        let MuxAction::ToChrome(sent) = &fwd[0] else {
            panic!("expected ToChrome");
        };
        let chrome_id = sent["id"].as_u64().unwrap();
        assert_ne!(chrome_id, 7);

        let back = mux.on_chrome_msg(json!({ "id": chrome_id, "result": { "product": "Chrome" } }));
        assert_eq!(
            back,
            vec![MuxAction::ToClient(
                1,
                json!({ "id": 7, "result": { "product": "Chrome" } })
            )]
        );
    }

    #[test]
    fn get_targets_claims_initial_for_first_client_and_isolates_second() {
        let mut mux = HostMux::new();
        mux.on_client_connected(1);
        mux.on_client_connected(2);

        let fwd1 = mux.on_client_msg(
            1,
            json!({ "id": 1, "method": "Target.getTargets", "params": {} }),
        );
        let MuxAction::ToChrome(sent1) = &fwd1[0] else {
            panic!("expected ToChrome");
        };
        let cid1 = sent1["id"].as_u64().unwrap();
        let rep1 = mux.on_chrome_msg(json!({
            "id": cid1,
            "result": {
                "targetInfos": [{ "targetId": "T1", "type": "page", "url": "about:blank", "title": "" }]
            }
        }));
        assert_eq!(rep1.len(), 1);
        let MuxAction::ToClient(1, msg1) = &rep1[0] else {
            panic!("expected ToClient(1)");
        };
        assert_eq!(msg1["result"]["targetInfos"].as_array().unwrap().len(), 1);

        let fwd2 = mux.on_client_msg(
            2,
            json!({ "id": 1, "method": "Target.getTargets", "params": {} }),
        );
        let MuxAction::ToChrome(sent2) = &fwd2[0] else {
            panic!("expected ToChrome");
        };
        let cid2 = sent2["id"].as_u64().unwrap();
        let rep2 = mux.on_chrome_msg(json!({
            "id": cid2,
            "result": {
                "targetInfos": [{ "targetId": "T1", "type": "page", "url": "about:blank", "title": "" }]
            }
        }));
        let MuxAction::ToClient(2, msg2) = &rep2[0] else {
            panic!("expected ToClient(2)");
        };
        assert!(msg2["result"]["targetInfos"].as_array().unwrap().is_empty());
    }

    #[test]
    fn create_target_injects_new_window_and_buffers_early_target_created() {
        let mut mux = HostMux::new();
        mux.on_client_connected(1);
        mux.on_client_connected(2);

        let fwd = mux.on_client_msg(
            2,
            json!({ "id": 3, "method": "Target.createTarget", "params": { "url": "https://example.com" } }),
        );
        let MuxAction::ToChrome(sent) = &fwd[0] else {
            panic!("expected ToChrome");
        };
        assert_eq!(sent["params"]["newWindow"], json!(true));
        let chrome_id = sent["id"].as_u64().unwrap();

        // Chrome emits Target.targetCreated BEFORE Target.createTarget response.
        let early = mux.on_chrome_msg(json!({
            "method": "Target.targetCreated",
            "params": {
                "targetInfo": { "targetId": "T2", "type": "page", "url": "https://example.com", "title": "" }
            }
        }));
        assert!(early.is_empty());

        let rep = mux.on_chrome_msg(json!({
            "id": chrome_id,
            "result": { "targetId": "T2" }
        }));
        assert_eq!(rep.len(), 2);
        assert!(matches!(&rep[0], MuxAction::ToClient(2, v) if v["id"] == 3));
        assert!(
            matches!(&rep[1], MuxAction::ToClient(2, v) if v["method"] == "Target.targetCreated")
        );
    }

    #[test]
    fn routes_popups_by_opener_sessions_by_owner_and_closes_on_disconnect() {
        let mut mux = HostMux::new();
        mux.on_client_connected(1);
        mux.on_client_connected(2);
        mux.target_owner.insert("T1".to_string(), 1);
        mux.target_owner.insert("T2".to_string(), 2);

        // Popup opened by T1 routes only to client 1.
        let popup = mux.on_chrome_msg(json!({
            "method": "Target.targetCreated",
            "params": {
                "targetInfo": { "targetId": "T3", "type": "page", "openerId": "T1", "url": "", "title": "" }
            }
        }));
        assert_eq!(popup.len(), 1);
        assert!(matches!(&popup[0], MuxAction::ToClient(1, _)));

        // Attach to T2 for client 2 and verify session event routing.
        let attach = mux.on_client_msg(
            2,
            json!({ "id": 9, "method": "Target.attachToTarget", "params": { "targetId": "T2", "flatten": true } }),
        );
        let MuxAction::ToChrome(sent) = &attach[0] else {
            panic!("expected ToChrome");
        };
        let _ = mux.on_chrome_msg(json!({
            "id": sent["id"],
            "result": { "sessionId": "S2" }
        }));
        let ev = mux.on_chrome_msg(json!({
            "method": "Page.loadEventFired",
            "sessionId": "S2",
            "params": {}
        }));
        assert_eq!(ev.len(), 1);
        assert!(matches!(&ev[0], MuxAction::ToClient(2, _)));

        // Disconnecting client 1 closes T1 and T3, leaving T2 intact.
        let disc = mux.on_client_disconnected(1);
        assert_eq!(disc.len(), 2);
        assert!(disc
            .iter()
            .all(|a| matches!(a, MuxAction::ToChrome(v) if v["method"] == "Target.closeTarget")));
        assert_eq!(mux.target_owner.get("T2"), Some(&2));
    }
}
