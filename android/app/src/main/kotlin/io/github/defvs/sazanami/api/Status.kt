package io.github.defvs.sazanami.api

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

// `GET /api/status` (SPEC §10), the fields the shell uses. Areas read more of it with their own classes, or add
// fields here (append only; every field optional or with a default, as the daemon may omit it).

@Serializable
data class NodeStatus(
    /** The main identity (`szn1…`). */
    val identity: String = "",
    /** Its fingerprint, for people to compare. */
    val fp: String? = null,
    /** Its display name, when it set one. */
    val name: String? = null,
    /** This node's device key. */
    val device: String? = null,
    /** The daemon's version. */
    val version: String? = null,
    /** The API's address (`127.0.0.1:<port>`). */
    val api: String? = null,
    /** The network part; absent with the network off. */
    val net: NetStatus? = null,
)

@Serializable
data class NetStatus(
    val running: Boolean = false,
    @SerialName("peer_id") val peerId: String? = null,
    /** Addresses this node listens on, each ending with `/p2p/<peer id>`. */
    val listen: List<String> = emptyList(),
    /** Peers connected now. */
    val connected: Int = 0,
    @SerialName("routing_peers") val routingPeers: Int = 0,
    val syncing: Boolean = false,
)
