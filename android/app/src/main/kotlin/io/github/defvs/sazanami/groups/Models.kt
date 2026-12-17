package io.github.defvs.sazanami.groups

import io.github.defvs.sazanami.settings.Fmt
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

// The API's answers and bodies for private groups (SPEC §13, Local API).

@Serializable
data class GroupsAnswer(val groups: List<GroupSummary> = emptyList())

@Serializable
data class Person(val key: String = "", val fp: String? = null, val name: String? = null) {
    val display: String get() = Fmt.userName(name, fp, key)
}

/** A group as `GET /api/groups` lists it. */
@Serializable
data class GroupSummary(
    val id: String = "",
    val name: String = "",
    /** founder, member. */
    val role: String = "member",
    /** joining, joined, refused, removed. */
    val state: String = "joined",
    val founder: Person? = null,
    @SerialName("as") val asPerson: Person? = null,
    val members: Int = 0,
    val online: Int = 0,
    val folder: String? = null,
    val error: String? = null,
    @SerialName("expires_ms") val expiresMs: Long? = null,
) {
    val isFounder: Boolean get() = role == "founder"
}

/** `GET /api/groups/{id}`: the summary with its members and invites. */
@Serializable
data class GroupDetail(
    val id: String = "",
    val name: String = "",
    val role: String = "member",
    val state: String = "joined",
    val founder: Person? = null,
    @SerialName("as") val asPerson: Person? = null,
    val members: List<Member> = emptyList(),
    val invites: List<Invite> = emptyList(),
    val folder: String? = null,
    val error: String? = null,
    @SerialName("expires_ms") val expiresMs: Long? = null,
    val records: Long = 0,
) {
    val isFounder: Boolean get() = role == "founder"
}

@Serializable
data class Member(
    val key: String = "",
    val fp: String? = null,
    val name: String? = null,
    /** founder, member. */
    val role: String = "member",
    /** member, removed. */
    val state: String = "member",
    @SerialName("since_ms") val sinceMs: Long? = null,
    val online: Boolean = false,
    val you: Boolean = false,
) {
    val display: String get() = Fmt.userName(name, fp, key)
    val isFounder: Boolean get() = role == "founder"
}

@Serializable
data class Invite(
    val id: String = "",
    val name: String? = null,
    /** The link while the invite is open. */
    val link: String? = null,
    @SerialName("created_ms") val createdMs: Long? = null,
    @SerialName("expires_ms") val expiresMs: Long? = null,
    /** open, used, expired, cancelled. */
    val state: String = "open",
    @SerialName("used_by") val usedBy: Person? = null,
    @SerialName("used_ms") val usedMs: Long? = null,
)

@Serializable
data class NameBody(val name: String)

@Serializable
data class InviteBody(val name: String? = null)

@Serializable
data class JoinBody(val link: String)

@Serializable
data class MemberBody(val key: String)
