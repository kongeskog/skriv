package com.kongeskog.skriv

import android.app.PendingIntent
import android.app.role.RoleManager
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Build
import android.provider.ContactsContract
import android.provider.Telephony
import android.telephony.SmsManager
import android.telephony.SubscriptionManager
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.Person
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import com.kongeskog.skriv.ffi.FfiAttachmentMeta
import com.kongeskog.skriv.ffi.FfiContact
import com.kongeskog.skriv.ffi.FfiInlineAttachment
import com.kongeskog.skriv.ffi.FfiMessage
import com.kongeskog.skriv.ffi.FfiMmsPart
import com.kongeskog.skriv.ffi.FfiThreadFlags
import com.kongeskog.skriv.ffi.FfiThreadSummary
import com.kongeskog.skriv.ffi.decodeMmsNotification
import com.kongeskog.skriv.ffi.decodeMmsRetrieve
import com.kongeskog.skriv.ffi.encodeMmsAck
import com.kongeskog.skriv.ffi.encodeMmsSendReq
import com.kongeskog.skriv.ui.UiAttachment
import com.kongeskog.skriv.ui.UiContact
import com.kongeskog.skriv.ui.UiMessage
import com.kongeskog.skriv.ui.UiMessageStatus
import com.kongeskog.skriv.ui.UiSearchHit
import com.kongeskog.skriv.ui.UiSimSlot
import com.kongeskog.skriv.ui.UiThread
import java.io.ByteArrayOutputStream
import java.io.File
import java.text.SimpleDateFormat
import java.util.Calendar
import java.util.Date
import java.util.Locale
import java.util.UUID

/**
 * Reads and writes Android's Telephony SMS/MMS ContentProvider and ContactsProvider,
 * using Skriv's Rust OMA MMS 1.2 PDU codec via BoltFFI for all binary MMS parsing/encoding.
 * Never logs message bodies, phone numbers, or contact names.
 */
class TelephonyRepository(
    private val context: Context,
    private val prefs: SharedPreferences,
) {
    private val cr get() = context.contentResolver

    fun isDefaultSmsApp(): Boolean {
        val rm = context.getSystemService(RoleManager::class.java)
        return rm?.isRoleHeld(RoleManager.ROLE_SMS) == true ||
            Telephony.Sms.getDefaultSmsPackage(context) == context.packageName
    }

    fun hasSmsPermissions(): Boolean =
        ContextCompat.checkSelfPermission(context, android.Manifest.permission.READ_SMS) ==
            PackageManager.PERMISSION_GRANTED

    fun hasContactsPermission(): Boolean =
        ContextCompat.checkSelfPermission(context, android.Manifest.permission.READ_CONTACTS) ==
            PackageManager.PERMISSION_GRANTED

    fun listSimSlots(): List<UiSimSlot> {
        if (ContextCompat.checkSelfPermission(context, android.Manifest.permission.READ_PHONE_STATE)
            != PackageManager.PERMISSION_GRANTED
        ) {
            return emptyList()
        }
        val sm = context.getSystemService(SubscriptionManager::class.java) ?: return emptyList()
        return runCatching {
            sm.activeSubscriptionInfoList.orEmpty().map {
                UiSimSlot(
                    subscriptionId = it.subscriptionId,
                    label = it.displayName?.toString()?.ifBlank { context.getString(R.string.app_sim_slot, it.simSlotIndex + 1) }
                        ?: context.getString(R.string.app_sim_slot, it.simSlotIndex + 1),
                )
            }
        }.getOrDefault(emptyList())
    }

    private fun smsManagerFor(subscriptionId: Int): SmsManager {
        val base = context.getSystemService(SmsManager::class.java)
        return if (subscriptionId > 0) {
            base.createForSubscriptionId(subscriptionId)
        } else {
            val defaultSub = SubscriptionManager.getDefaultSmsSubscriptionId()
            if (defaultSub != SubscriptionManager.INVALID_SUBSCRIPTION_ID) {
                base.createForSubscriptionId(defaultSub)
            } else {
                base
            }
        }
    }

    // --- Local per-thread metadata (pinned / muted / archived) ---

    fun getLocalFlags(threadId: Long): FfiThreadFlags = FfiThreadFlags(
        pinned = prefs.getBoolean("t_pin_$threadId", false),
        muted = prefs.getBoolean("t_mute_$threadId", false),
        archived = prefs.getBoolean("t_arch_$threadId", false),
        updatedAtMs = prefs.getLong("t_upd_$threadId", 0L),
    )

    fun saveLocalFlags(threadId: Long, flags: FfiThreadFlags) {
        val cur = prefs.getLong("t_upd_$threadId", 0L)
        if (flags.updatedAtMs >= cur) {
            prefs.edit()
                .putBoolean("t_pin_$threadId", flags.pinned)
                .putBoolean("t_mute_$threadId", flags.muted)
                .putBoolean("t_arch_$threadId", flags.archived)
                .putLong("t_upd_$threadId", flags.updatedAtMs)
                .apply()
        }
    }

    // --- Contacts ---

    fun loadContacts(): List<UiContact> {
        if (!hasContactsPermission()) return emptyList()
        val seen = LinkedHashMap<String, UiContact>()
        val projection = arrayOf(
            ContactsContract.CommonDataKinds.Phone.DISPLAY_NAME,
            ContactsContract.CommonDataKinds.Phone.NUMBER,
            ContactsContract.CommonDataKinds.Phone.NORMALIZED_NUMBER,
        )
        runCatching {
            cr.query(
                ContactsContract.CommonDataKinds.Phone.CONTENT_URI,
                projection,
                null,
                null,
                ContactsContract.CommonDataKinds.Phone.DISPLAY_NAME + " ASC",
            )?.use { c ->
                while (c.moveToNext()) {
                    val name = c.getString(0)?.trim().orEmpty()
                    val raw = c.getString(1)?.trim().orEmpty()
                    val norm = c.getString(2)?.takeIf { it.isNotBlank() } ?: PhoneUtils.normalize(raw)
                    if (norm.isNotEmpty() && !seen.containsKey(norm)) {
                        seen[norm] = UiContact(
                            name = name.ifBlank { raw },
                            phoneDisplay = raw,
                            phoneNormalized = norm,
                        )
                    }
                }
            }
        }
        return seen.values.toList()
    }

    @Volatile private var cachedContacts: Map<String, String>? = null
    @Volatile private var cachedContactsAtMs: Long = 0L

    private fun contactLookupMap(): Map<String, String> {
        val now = System.currentTimeMillis()
        val existing = cachedContacts
        if (existing != null && now - cachedContactsAtMs < 30_000L) {
            return existing
        }
        val map = HashMap<String, String>()
        for (c in loadContacts()) {
            map[c.phoneNormalized] = c.name
            val tail = PhoneUtils.last10(c.phoneNormalized)
            if (tail.length >= 7) map[tail] = c.name
        }
        cachedContacts = map
        cachedContactsAtMs = now
        return map
    }

    private fun resolveDisplayName(address: String, contacts: Map<String, String>): String {
        val norm = PhoneUtils.normalize(address)
        return contacts[norm] ?: contacts[PhoneUtils.last10(norm)] ?: address
    }

    // --- Conversations ---

    fun loadThreads(): List<UiThread> {
        if (!hasSmsPermissions()) return emptyList()
        val contacts = contactLookupMap()
        val canonicalMap = loadCanonicalAddresses()
        val out = ArrayList<UiThread>()

        val uri = Uri.parse("content://mms-sms/conversations?simple=true")
        runCatching {
            cr.query(
                uri,
                arrayOf("_id", "date", "recipient_ids", "snippet", "read", "message_count"),
                null,
                null,
                "date DESC",
            )?.use { c ->
                while (c.moveToNext()) {
                    val threadId = c.getLong(0)
                    val dateMs = c.getLong(1)
                    val recipientIds = c.getString(2).orEmpty()
                    val rawSnippet = c.getString(3).orEmpty().trim()
                    val isRead = c.getInt(4) == 1
                    val msgCount = if (c.columnCount > 5) c.getInt(5) else -1

                    val snippet = when {
                        rawSnippet.isNotEmpty() -> rawSnippet
                        msgCount == 0 -> ""
                        else -> resolveLatestSnippet(threadId)
                    }

                    val addresses = recipientIds.split(" ")
                        .mapNotNull { it.toLongOrNull() }
                        .mapNotNull { canonicalMap[it] }
                        .ifEmpty { listOf(context.getString(R.string.app_unknown)) }
                    val isGroup = addresses.size > 1
                    val title = addresses.joinToString(", ") { resolveDisplayName(it, contacts) }
                    val telephonyUnread = if (isRead) 0 else countUnreadInThread(threadId)
                    val manualUnread = prefs.getBoolean("t_unread_$threadId", false)
                    val unread = maxOf(telephonyUnread, if (manualUnread) 1 else 0)
                    val flags = getLocalFlags(threadId)
                    out.add(
                        UiThread(
                            id = threadId,
                            recipients = addresses,
                            title = title,
                            snippet = snippet,
                            timeLabel = if (dateMs > 0L) PhoneUtils.formatShortTime(dateMs) else "",
                            lastMsgMs = dateMs,
                            unreadCount = unread,
                            isGroup = isGroup,
                            pinned = flags.pinned,
                            muted = flags.muted,
                            archived = flags.archived,
                        ),
                    )
                }
            }
        }
        return out.sortedWith(compareByDescending<UiThread> { it.pinned }.thenByDescending { it.lastMsgMs })
    }

    /**
     * Android's threads.snippet column is blank for MMS messages (even when they contain caption text)
     * and for empty threads. Inspect the latest SMS/MMS row so photo+text shows its text,
     * photo-only shows "Photo", and empty threads remain cleanly blank.
     */
    private fun resolveLatestSnippet(threadId: Long): String {
        var latestSmsMs = -1L
        var latestSmsBody = ""
        runCatching {
            cr.query(
                Telephony.Sms.CONTENT_URI,
                arrayOf("date", "body"),
                "thread_id = ?",
                arrayOf(threadId.toString()),
                "date DESC LIMIT 1",
            )?.use { c ->
                if (c.moveToFirst()) {
                    latestSmsMs = c.getLong(0)
                    latestSmsBody = c.getString(1).orEmpty().trim()
                }
            }
        }

        var latestMmsMs = -1L
        var latestMmsId = -1L
        runCatching {
            cr.query(
                Telephony.Mms.CONTENT_URI,
                arrayOf("_id", "date"),
                "thread_id = ?",
                arrayOf(threadId.toString()),
                "date DESC LIMIT 1",
            )?.use { c ->
                if (c.moveToFirst()) {
                    latestMmsId = c.getLong(0)
                    latestMmsMs = c.getLong(1) * 1000L
                }
            }
        }

        if (latestSmsMs < 0L && latestMmsMs < 0L) return ""
        if (latestSmsMs >= latestMmsMs) return latestSmsBody

        val (body, attachments) = loadMmsParts(latestMmsId)
        val trimmed = body.trim()
        return when {
            trimmed.isNotEmpty() -> trimmed
            attachments.any { it.mimeType.startsWith("image/") } -> context.getString(R.string.app_photo)
            attachments.isNotEmpty() -> context.getString(R.string.app_attachment)
            else -> ""
        }
    }

    private fun loadCanonicalAddresses(): Map<Long, String> {
        val map = HashMap<Long, String>()
        runCatching {
            cr.query(
                Uri.parse("content://mms-sms/canonical-addresses"),
                arrayOf("_id", "address"),
                null,
                null,
                null,
            )?.use { c ->
                while (c.moveToNext()) {
                    val id = c.getLong(0)
                    val addr = c.getString(1)?.trim().orEmpty()
                    if (addr.isNotEmpty()) map[id] = addr
                }
            }
        }
        return map
    }

    private fun countUnreadInThread(threadId: Long): Int {
        var total = 0
        runCatching {
            cr.query(
                Telephony.Sms.CONTENT_URI,
                arrayOf("COUNT(*)"),
                "thread_id = ? AND read = 0",
                arrayOf(threadId.toString()),
                null,
            )?.use { if (it.moveToFirst()) total += it.getInt(0) }
        }
        runCatching {
            cr.query(
                Telephony.Mms.CONTENT_URI,
                arrayOf("COUNT(*)"),
                "thread_id = ? AND read = 0",
                arrayOf(threadId.toString()),
                null,
            )?.use { if (it.moveToFirst()) total += it.getInt(0) }
        }
        return total
    }

    // --- Messages (SMS + MMS merged chronologically) ---

    /**
     * Any outgoing SMS/MMS left in OUTBOX/QUEUED for more than 90 seconds has lost its
     * PendingIntent (e.g. app restart, update, or carrier timeout). Transition it to FAILED
     * so messages never stay stuck as "Sending…" forever on Kompakt or Desktop.
     */
    fun failStaleOutboxMessages(staleAfterMs: Long = 90_000L): Int {
        if (!hasSmsPermissions() || !isDefaultSmsApp()) return 0
        var updated = 0
        val smsCutoffMs = System.currentTimeMillis() - staleAfterMs
        runCatching {
            val vals = ContentValues().apply {
                put(Telephony.Sms.TYPE, Telephony.Sms.MESSAGE_TYPE_FAILED)
            }
            updated += cr.update(
                Telephony.Sms.CONTENT_URI,
                vals,
                "type IN (${Telephony.Sms.MESSAGE_TYPE_OUTBOX}, ${Telephony.Sms.MESSAGE_TYPE_QUEUED}) AND date < ?",
                arrayOf(smsCutoffMs.toString()),
            )
        }
        val mmsCutoffSecs = (System.currentTimeMillis() - staleAfterMs) / 1000L
        runCatching {
            val vals = ContentValues().apply {
                put(Telephony.Mms.MESSAGE_BOX, Telephony.Mms.MESSAGE_BOX_FAILED)
            }
            updated += cr.update(
                Telephony.Mms.CONTENT_URI,
                vals,
                "msg_box = ${Telephony.Mms.MESSAGE_BOX_OUTBOX} AND date < ?",
                arrayOf(mmsCutoffSecs.toString()),
            )
        }
        return updated
    }

    fun loadMessages(
        threadId: Long,
        limit: Int = 200,
        isGroupHint: Boolean? = null,
        singleRecipientHint: String? = null,
    ): List<UiMessage> {
        if (!hasSmsPermissions()) return emptyList()
        val contacts = contactLookupMap()
        val msgs = ArrayList<UiMessage>()

        // 1. SMS messages
        runCatching {
            cr.query(
                Telephony.Sms.CONTENT_URI,
                arrayOf("_id", "address", "body", "date", "type", "status", "sub_id"),
                "thread_id = ?",
                arrayOf(threadId.toString()),
                "date DESC LIMIT $limit",
            )?.use { c ->
                while (c.moveToNext()) {
                    val id = c.getLong(0)
                    val addr = c.getString(1).orEmpty()
                    val body = c.getString(2).orEmpty()
                    val ts = c.getLong(3)
                    val type = c.getInt(4)
                    val smsStatus = c.getInt(5)
                    val incoming = type == Telephony.Sms.MESSAGE_TYPE_INBOX
                    val status = when {
                        incoming -> UiMessageStatus.Received
                        type == Telephony.Sms.MESSAGE_TYPE_FAILED -> UiMessageStatus.Failed
                        type == Telephony.Sms.MESSAGE_TYPE_OUTBOX || type == Telephony.Sms.MESSAGE_TYPE_QUEUED -> UiMessageStatus.Sending
                        smsStatus == Telephony.Sms.STATUS_COMPLETE -> UiMessageStatus.Delivered
                        else -> UiMessageStatus.Sent
                    }
                    msgs.add(
                        UiMessage(
                            id = "sms:$id",
                            threadId = threadId,
                            sender = addr,
                            senderName = if (incoming) resolveDisplayName(addr, contacts) else null,
                            body = body,
                            timeLabel = PhoneUtils.formatClock(ts),
                            dateLabel = PhoneUtils.formatDateHeader(ts),
                            timestampMs = ts,
                            incoming = incoming,
                            isMms = false,
                            status = status,
                            attachments = emptyList(),
                        ),
                    )
                }
            }
        }

        // 2. MMS messages (date column is in seconds!) — batch parts query to avoid N+1 Binder IPC.
        data class RawMmsRow(val id: Long, val tsMs: Long, val box: Int, val incoming: Boolean)
        val rawMms = ArrayList<RawMmsRow>()
        runCatching {
            cr.query(
                Telephony.Mms.CONTENT_URI,
                arrayOf("_id", "date", "msg_box", "sub_id"),
                "thread_id = ?",
                arrayOf(threadId.toString()),
                "date DESC LIMIT $limit",
            )?.use { c ->
                while (c.moveToNext()) {
                    val mmsId = c.getLong(0)
                    val tsMs = c.getLong(1) * 1000L
                    val box = c.getInt(2)
                    val incoming = box == Telephony.Mms.MESSAGE_BOX_INBOX
                    rawMms.add(RawMmsRow(mmsId, tsMs, box, incoming))
                }
            }
        }

        if (rawMms.isNotEmpty()) {
            val partsByMid = loadMmsPartsBulk(rawMms.map { it.id })
            val known1to1 = isGroupHint == false && !singleRecipientHint.isNullOrBlank()
            val known1to1Name = if (known1to1) resolveDisplayName(singleRecipientHint!!, contacts) else null
            for (row in rawMms) {
                val (sender, senderName) = when {
                    !row.incoming -> "" to null
                    known1to1 -> singleRecipientHint!! to known1to1Name
                    else -> {
                        val s = loadMmsSender(row.id).orEmpty()
                        s to if (s.isNotBlank()) resolveDisplayName(s, contacts) else null
                    }
                }
                val (body, attachments) = partsByMid[row.id] ?: ("" to emptyList())
                val status = when {
                    row.incoming -> UiMessageStatus.Received
                    row.box == Telephony.Mms.MESSAGE_BOX_FAILED -> UiMessageStatus.Failed
                    row.box == Telephony.Mms.MESSAGE_BOX_OUTBOX -> UiMessageStatus.Sending
                    else -> UiMessageStatus.Sent
                }
                msgs.add(
                    UiMessage(
                        id = "mms:${row.id}",
                        threadId = threadId,
                        sender = sender,
                        senderName = senderName,
                        body = body,
                        timeLabel = PhoneUtils.formatClock(row.tsMs),
                        dateLabel = PhoneUtils.formatDateHeader(row.tsMs),
                        timestampMs = row.tsMs,
                        incoming = row.incoming,
                        isMms = true,
                        status = status,
                        attachments = attachments,
                    ),
                )
            }
        }

        msgs.sortBy { it.timestampMs }
        return if (msgs.size > limit) msgs.subList(msgs.size - limit, msgs.size) else msgs
    }

    private fun loadMmsPartsBulk(mmsIds: List<Long>): Map<Long, Pair<String, List<UiAttachment>>> {
        if (mmsIds.isEmpty()) return emptyMap()
        val texts = HashMap<Long, StringBuilder>(mmsIds.size)
        val atts = HashMap<Long, MutableList<UiAttachment>>()
        for (chunk in mmsIds.chunked(100)) {
            val inList = chunk.joinToString(",")
            runCatching {
                cr.query(
                    Uri.parse("content://mms/part"),
                    arrayOf("_id", "mid", "ct", "name", "text", "_data"),
                    "mid IN ($inList)",
                    null,
                    "_id ASC",
                )?.use { c ->
                    while (c.moveToNext()) {
                        val partId = c.getLong(0)
                        val mid = c.getLong(1)
                        val ct = c.getString(2).orEmpty()
                        val name = c.getString(3)
                        val text = c.getString(4)
                        val dataPath = c.getString(5)
                        if (ct.equals("text/plain", ignoreCase = true)) {
                            val content = if (dataPath != null) {
                                readMmsPartBytes(partId.toString())?.toString(Charsets.UTF_8).orEmpty()
                            } else {
                                text.orEmpty()
                            }
                            if (content.isNotBlank()) {
                                val sb = texts.getOrPut(mid) { StringBuilder() }
                                if (sb.isNotEmpty()) sb.append('\n')
                                sb.append(content)
                            }
                        } else if (!ct.equals("application/smil", ignoreCase = true)) {
                            val size = if (dataPath != null) {
                                runCatching { File(dataPath).length().coerceAtLeast(0L) }.getOrDefault(0L)
                            } else {
                                0L
                            }
                            atts.getOrPut(mid) { ArrayList(2) }.add(
                                UiAttachment(
                                    partId = partId.toString(),
                                    mimeType = ct,
                                    filename = name,
                                    sizeBytes = size,
                                ),
                            )
                        }
                    }
                }
            }
        }
        val out = HashMap<Long, Pair<String, List<UiAttachment>>>(mmsIds.size)
        for (id in mmsIds) {
            out[id] = (texts[id]?.toString() ?: "") to (atts[id] ?: emptyList())
        }
        return out
    }

    private fun loadMmsSender(mmsId: Long): String? {
        return runCatching {
            cr.query(
                Uri.parse("content://mms/$mmsId/addr"),
                arrayOf("address", "type"),
                "type = 137", // PduHeaders.FROM
                null,
                null,
            )?.use { c ->
                if (c.moveToFirst()) c.getString(0) else null
            }
        }.getOrNull()
    }

    private fun loadMmsParts(mmsId: Long): Pair<String, List<UiAttachment>> {
        val textBuf = StringBuilder()
        val attachments = ArrayList<UiAttachment>()
        runCatching {
            cr.query(
                Uri.parse("content://mms/part"),
                arrayOf("_id", "ct", "name", "text", "_data"),
                "mid = ?",
                arrayOf(mmsId.toString()),
                null,
            )?.use { c ->
                while (c.moveToNext()) {
                    val partId = c.getLong(0)
                    val ct = c.getString(1).orEmpty()
                    val name = c.getString(2)
                    val text = c.getString(3)
                    val dataPath = c.getString(4)
                    if (ct.equals("text/plain", ignoreCase = true)) {
                        val content = if (dataPath != null) {
                            readMmsPartBytes(partId.toString())?.toString(Charsets.UTF_8).orEmpty()
                        } else {
                            text.orEmpty()
                        }
                        if (content.isNotBlank()) {
                            if (textBuf.isNotEmpty()) textBuf.append('\n')
                            textBuf.append(content)
                        }
                    } else if (!ct.equals("application/smil", ignoreCase = true)) {
                        val size = runCatching {
                            cr.openAssetFileDescriptor(Uri.parse("content://mms/part/$partId"), "r")
                                ?.use { it.length.coerceAtLeast(0) } ?: 0L
                        }.getOrDefault(0L)
                        attachments.add(
                            UiAttachment(
                                partId = partId.toString(),
                                mimeType = ct,
                                filename = name,
                                sizeBytes = size,
                            ),
                        )
                    }
                }
            }
        }
        return textBuf.toString() to attachments
    }

    fun readMmsPartBytes(partId: String): ByteArray? {
        return runCatching {
            cr.openInputStream(Uri.parse("content://mms/part/$partId"))?.use { it.readBytes() }
        }.getOrNull()
    }

    fun readMmsPartMeta(partId: String): Pair<String, String?>? {
        return runCatching {
            cr.query(
                Uri.parse("content://mms/part/$partId"),
                arrayOf("ct", "name"),
                null,
                null,
                null,
            )?.use { c ->
                if (c.moveToFirst()) c.getString(0).orEmpty() to c.getString(1) else null
            }
        }.getOrNull()
    }

    fun searchLocal(query: String): List<UiSearchHit> {
        if (!hasSmsPermissions() || query.isBlank()) return emptyList()
        val threads = loadThreads().associateBy { it.id }
        val hits = ArrayList<UiSearchHit>()
        runCatching {
            cr.query(
                Telephony.Sms.CONTENT_URI,
                arrayOf("_id", "thread_id", "body", "date"),
                "body LIKE ?",
                arrayOf("%$query%"),
                "date DESC LIMIT 50",
            )?.use { c ->
                while (c.moveToNext()) {
                    val id = c.getLong(0)
                    val tid = c.getLong(1)
                    val body = c.getString(2).orEmpty()
                    val ts = c.getLong(3)
                    hits.add(
                        UiSearchHit(
                            msgId = "sms:$id",
                            threadId = tid,
                            threadTitle = threads[tid]?.title ?: context.getString(R.string.app_conversation),
                            body = body,
                            timeLabel = PhoneUtils.formatShortTime(ts),
                        ),
                    )
                }
            }
        }
        return hits
    }

    fun getOrCreateThreadId(recipients: List<String>): Long {
        return runCatching {
            Telephony.Threads.getOrCreateThreadId(context, recipients.toSet())
        }.getOrDefault(0L)
    }

    // --- Sending SMS ---

    fun sendSms(
        recipients: List<String>,
        body: String,
        subscriptionId: Int = -1,
        clientMsgId: String? = null,
    ): Triple<String, Long, Int> {
        val target = recipients.firstOrNull() ?: error("No recipient")
        val threadId = getOrCreateThreadId(listOf(target))
        val now = System.currentTimeMillis()
        val values = ContentValues().apply {
            put(Telephony.Sms.ADDRESS, target)
            put(Telephony.Sms.BODY, body)
            put(Telephony.Sms.DATE, now)
            put(Telephony.Sms.READ, 1)
            put(Telephony.Sms.TYPE, Telephony.Sms.MESSAGE_TYPE_OUTBOX)
            put(Telephony.Sms.THREAD_ID, threadId)
            if (subscriptionId > 0) put(Telephony.Sms.SUBSCRIPTION_ID, subscriptionId)
        }
        val insertedUri = runCatching { cr.insert(Telephony.Sms.CONTENT_URI, values) }.getOrNull()
        val smsId = insertedUri?.lastPathSegment ?: "local-${UUID.randomUUID()}"
        val msgId = "sms:$smsId"

        val mgr = smsManagerFor(subscriptionId)
        val parts = mgr.divideMessage(body)
        val sentIntents = ArrayList<PendingIntent>(parts.size)
        val deliveryIntents = ArrayList<PendingIntent>(parts.size)
        for (i in parts.indices) {
            val sentIntent = Intent(context, SmsStatusReceiver::class.java).apply {
                action = SmsStatusReceiver.ACTION_SENT
                putExtra("msg_id", msgId)
                putExtra("sms_uri", insertedUri?.toString())
                putExtra("client_msg_id", clientMsgId)
            }
            val delivIntent = Intent(context, SmsStatusReceiver::class.java).apply {
                action = SmsStatusReceiver.ACTION_DELIVERED
                putExtra("msg_id", msgId)
                putExtra("sms_uri", insertedUri?.toString())
                putExtra("client_msg_id", clientMsgId)
            }
            val reqCode = (smsId.hashCode() * 31 + i) and 0x7FFFFFFF
            val piFlags = PendingIntent.FLAG_UPDATE_CURRENT or
                if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.S) {
                    PendingIntent.FLAG_MUTABLE
                } else {
                    0
                }
            sentIntents.add(
                PendingIntent.getBroadcast(
                    context,
                    reqCode,
                    sentIntent,
                    piFlags,
                ),
            )
            deliveryIntents.add(
                PendingIntent.getBroadcast(
                    context,
                    reqCode + 100_000,
                    delivIntent,
                    piFlags,
                ),
            )
        }
        mgr.sendMultipartTextMessage(target, null, parts, sentIntents, deliveryIntents)
        return Triple(msgId, threadId, 0) // 0 = Sending
    }

    // --- Sending 1:1 and Group MMS via Rust OMA MMS 1.2 PDU codec + Android 12 SmsManager ---

    fun sendMms(
        recipients: List<String>,
        body: String,
        attachments: List<FfiInlineAttachment>,
        subscriptionId: Int = -1,
        clientMsgId: String? = null,
    ): Triple<String, Long, Int> {
        require(recipients.isNotEmpty()) { "No MMS recipients" }
        val threadId = getOrCreateThreadId(recipients)
        val txId = "skriv-${System.currentTimeMillis()}"

        val mmsParts = attachments.mapIndexed { idx, att ->
            val shouldCompress = att.mimeType.startsWith("image/") &&
                !att.mimeType.equals("image/gif", ignoreCase = true) &&
                (att.data.size > 250_000 || !att.mimeType.equals("image/jpeg", ignoreCase = true))
            val compressed = if (shouldCompress) {
                compressImageForMms(att.data, maxBytes = 300_000)
            } else {
                att.data
            }
            val finalMime = if (shouldCompress) "image/jpeg" else att.mimeType
            FfiMmsPart(
                contentType = finalMime,
                contentId = "part$idx",
                filename = if (shouldCompress) {
                    val base = (att.filename ?: "photo$idx").substringBeforeLast('.')
                    "$base.jpg"
                } else {
                    att.filename ?: "attachment$idx"
                },
                data = compressed,
            )
        }

        val pduBytes = encodeMmsSendReq(
            transactionId = txId,
            recipients = recipients,
            subject = null,
            text = body.takeIf { it.isNotBlank() },
            attachments = mmsParts,
        )

        // Persist outgoing MMS in Telephony.Mms.Outbox
        val mmsId = persistMmsMessage(
            threadId = threadId,
            box = Telephony.Mms.MESSAGE_BOX_OUTBOX,
            from = null,
            to = recipients,
            text = body.takeIf { it.isNotBlank() },
            parts = mmsParts,
            read = true,
            dateSecs = System.currentTimeMillis() / 1000L,
        )
        val msgId = "mms:$mmsId"

        val mmsDir = File(context.cacheDir, "mms").apply { mkdirs() }
        val pduFile = File(mmsDir, "$txId.pdu").apply { writeBytes(pduBytes) }
        val pduUri = FileProvider.getUriForFile(context, "${context.packageName}.mmsprovider", pduFile)

        val sentIntent = Intent(context, SmsStatusReceiver::class.java).apply {
            action = SmsStatusReceiver.ACTION_MMS_SENT
            putExtra("msg_id", msgId)
            putExtra("mms_id", mmsId)
            putExtra("pdu_path", pduFile.absolutePath)
            putExtra("client_msg_id", clientMsgId)
        }
        val mmsPiFlags = PendingIntent.FLAG_UPDATE_CURRENT or
            if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.S) {
                PendingIntent.FLAG_MUTABLE
            } else {
                0
            }
        val pi = PendingIntent.getBroadcast(
            context,
            txId.hashCode() and 0x7FFFFFFF,
            sentIntent,
            mmsPiFlags,
        )

        for (pkg in listOf("com.android.mms.service", "com.android.phone")) {
            runCatching {
                context.grantUriPermission(
                    pkg,
                    pduUri,
                    Intent.FLAG_GRANT_READ_URI_PERMISSION,
                )
            }
        }
        val mgr = smsManagerFor(subscriptionId)
        mgr.sendMultimediaMessage(context, pduUri, null, null, pi)
        return Triple(msgId, threadId, 0)
    }

    // --- Incoming MMS WAP Push & Download ---

    fun handleIncomingWapPush(pdu: ByteArray, subscriptionId: Int) {
        val notif = runCatching { decodeMmsNotification(pdu) }.getOrElse {
            Log.w(TAG, "Failed to decode WAP MMS notification")
            return
        }
        val mmsDir = File(context.cacheDir, "mms").apply { mkdirs() }
        val outFile = File(mmsDir, "dl_${System.currentTimeMillis()}.pdu")
        outFile.createNewFile()
        val outUri = FileProvider.getUriForFile(context, "${context.packageName}.mmsprovider", outFile)

        val doneIntent = Intent(context, MmsDownloadReceiver::class.java).apply {
            action = MmsDownloadReceiver.ACTION_MMS_DOWNLOADED
            putExtra("pdu_path", outFile.absolutePath)
            putExtra("tx_id", notif.transactionId)
            putExtra("sub_id", subscriptionId)
        }
        val pi = PendingIntent.getBroadcast(
            context,
            notif.transactionId.hashCode() and 0x7FFFFFFF,
            doneIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        smsManagerFor(subscriptionId).downloadMultimediaMessage(
            context,
            notif.contentLocation,
            outUri,
            null,
            pi,
        )
    }

    fun handleDownloadedMmsPdu(pduFile: File, txId: String?, subscriptionId: Int) {
        val bytes = runCatching { pduFile.readBytes() }.getOrNull() ?: return
        pduFile.delete()
        val retrieved = runCatching { decodeMmsRetrieve(bytes) }.getOrElse {
            Log.w(TAG, "Failed to decode retrieved MMS PDU")
            return
        }
        val allParticipants = buildSet {
            retrieved.from?.takeIf { it.isNotBlank() }?.let { add(it) }
            addAll(retrieved.to.filter { it.isNotBlank() })
            addAll(retrieved.cc.filter { it.isNotBlank() })
        }
        val threadId = getOrCreateThreadId(allParticipants.toList().ifEmpty { listOf(context.getString(R.string.app_unknown)) })
        val textBody = retrieved.parts
            .filter { it.contentType.equals("text/plain", ignoreCase = true) }
            .joinToString("\n") { it.data.toString(Charsets.UTF_8) }
        val mediaParts = retrieved.parts.filterNot {
            it.contentType.equals("text/plain", ignoreCase = true) ||
                it.contentType.equals("application/smil", ignoreCase = true)
        }
        persistMmsMessage(
            threadId = threadId,
            box = Telephony.Mms.MESSAGE_BOX_INBOX,
            from = retrieved.from,
            to = retrieved.to,
            text = textBody.takeIf { it.isNotBlank() },
            parts = mediaParts,
            read = false,
            dateSecs = retrieved.dateSecs ?: (System.currentTimeMillis() / 1000L),
        )
        // Acknowledge receipt to carrier
        if (!txId.isNullOrBlank()) {
            runCatching {
                val ackBytes = encodeMmsAck(txId)
                val ackFile = File(File(context.cacheDir, "mms").apply { mkdirs() }, "ack_$txId.pdu")
                ackFile.writeBytes(ackBytes)
                val ackUri = FileProvider.getUriForFile(context, "${context.packageName}.mmsprovider", ackFile)
                smsManagerFor(subscriptionId).sendMultimediaMessage(context, ackUri, null, null, null)
            }
        }
        val isGroup = allParticipants.size > 1
        val contacts = contactLookupMap()
        val groupTitle = if (isGroup) {
            allParticipants.joinToString(", ") { resolveDisplayName(it, contacts) }
        } else {
            null
        }
        val msgTimeMs = (retrieved.dateSecs?.times(1000L)) ?: System.currentTimeMillis()
        postIncomingNotification(
            threadId = threadId,
            sender = retrieved.from ?: "MMS",
            body = textBody.ifBlank { context.getString(R.string.app_photo_message) },
            conversationTitle = groupTitle,
            isGroup = isGroup,
            timestampMs = msgTimeMs,
        )
    }

    private fun persistMmsMessage(
        threadId: Long,
        box: Int,
        from: String?,
        to: List<String>,
        text: String?,
        parts: List<FfiMmsPart>,
        read: Boolean,
        dateSecs: Long,
    ): Long {
        val mmsVals = ContentValues().apply {
            put(Telephony.Mms.THREAD_ID, threadId)
            put(Telephony.Mms.DATE, dateSecs)
            put(Telephony.Mms.MESSAGE_BOX, box)
            put(Telephony.Mms.MESSAGE_TYPE, if (box == Telephony.Mms.MESSAGE_BOX_INBOX) 132 else 128)
            put(Telephony.Mms.READ, if (read) 1 else 0)
            put(Telephony.Mms.SEEN, if (read) 1 else 0)
            put(Telephony.Mms.MMS_VERSION, 18)
            put(Telephony.Mms.CONTENT_TYPE, "application/vnd.wap.multipart.mixed")
        }
        val mmsUri = cr.insert(Telephony.Mms.CONTENT_URI, mmsVals) ?: return 0L
        val mmsId = mmsUri.lastPathSegment?.toLongOrNull() ?: return 0L

        if (!from.isNullOrBlank()) {
            cr.insert(
                Uri.parse("content://mms/$mmsId/addr"),
                ContentValues().apply {
                    put("address", from)
                    put("type", 137) // FROM
                    put("charset", 106)
                },
            )
        }
        for (rcpt in to) {
            cr.insert(
                Uri.parse("content://mms/$mmsId/addr"),
                ContentValues().apply {
                    put("address", rcpt)
                    put("type", 151) // TO
                    put("charset", 106)
                },
            )
        }
        if (!text.isNullOrBlank()) {
            cr.insert(
                Uri.parse("content://mms/$mmsId/part"),
                ContentValues().apply {
                    put("ct", "text/plain")
                    put("chset", 106)
                    put("text", text)
                    put("cid", "<text0>")
                    put("name", "text0.txt")
                },
            )
        }
        for ((idx, p) in parts.withIndex()) {
            val partUri = cr.insert(
                Uri.parse("content://mms/$mmsId/part"),
                ContentValues().apply {
                    put("ct", p.contentType)
                    put("cid", "<${p.contentId ?: "part$idx"}>")
                    put("name", p.filename ?: "part$idx")
                },
            )
            if (partUri != null) {
                cr.openOutputStream(partUri)?.use { it.write(p.data) }
            }
        }
        return mmsId
    }

    // --- Mutations ---

    fun markThreadRead(threadId: Long): Boolean {
        prefs.edit()
            .remove("t_unread_$threadId")
            .putLong("t_upd_$threadId", System.currentTimeMillis())
            .apply()
        val vals = ContentValues().apply {
            put("read", 1)
            put("seen", 1)
        }
        runCatching {
            cr.update(Telephony.Sms.CONTENT_URI, vals, "thread_id = ? AND read = 0", arrayOf(threadId.toString()))
            cr.update(Telephony.Mms.CONTENT_URI, vals, "thread_id = ? AND read = 0", arrayOf(threadId.toString()))
        }
        NotificationManagerCompat.from(context).cancel(threadId.toInt())
        return true
    }

    fun markThreadUnread(threadId: Long): Boolean {
        prefs.edit()
            .putBoolean("t_unread_$threadId", true)
            .putLong("t_upd_$threadId", System.currentTimeMillis())
            .apply()
        val vals = ContentValues().apply { put("read", 0) }
        var updated = false
        // Prefer marking the latest INCOMING SMS/MMS unread so Android's threads.read trigger flips to 0 too.
        runCatching {
            cr.query(
                Telephony.Sms.CONTENT_URI,
                arrayOf("_id"),
                "thread_id = ? AND type = ${Telephony.Sms.MESSAGE_TYPE_INBOX}",
                arrayOf(threadId.toString()),
                "date DESC LIMIT 1",
            )?.use { c ->
                if (c.moveToFirst()) {
                    val id = c.getLong(0)
                    updated = cr.update(Uri.withAppendedPath(Telephony.Sms.CONTENT_URI, id.toString()), vals, null, null) > 0
                }
            }
        }
        if (!updated) {
            runCatching {
                cr.query(
                    Telephony.Mms.CONTENT_URI,
                    arrayOf("_id"),
                    "thread_id = ? AND msg_box = ${Telephony.Mms.MESSAGE_BOX_INBOX}",
                    arrayOf(threadId.toString()),
                    "date DESC LIMIT 1",
                )?.use { c ->
                    if (c.moveToFirst()) {
                        val id = c.getLong(0)
                        updated = cr.update(Uri.withAppendedPath(Telephony.Mms.CONTENT_URI, id.toString()), vals, null, null) > 0
                    }
                }
            }
        }
        return true
    }

    fun savePhotoToPictures(partId: String, mimeType: String, filename: String?): Boolean {
        val bytes = readMmsPartBytes(partId) ?: return false
        val ext = when {
            mimeType.contains("png", ignoreCase = true) -> "png"
            mimeType.contains("gif", ignoreCase = true) -> "gif"
            mimeType.contains("webp", ignoreCase = true) -> "webp"
            else -> "jpg"
        }
        val name = filename?.takeIf { it.isNotBlank() } ?: "Skriv_${System.currentTimeMillis()}.$ext"
        return runCatching {
            val cv = ContentValues().apply {
                put(android.provider.MediaStore.Images.Media.DISPLAY_NAME, name)
                put(android.provider.MediaStore.Images.Media.MIME_TYPE, mimeType.ifBlank { "image/jpeg" })
                put(android.provider.MediaStore.Images.Media.RELATIVE_PATH, "Pictures/Skriv")
            }
            val uri = cr.insert(android.provider.MediaStore.Images.Media.EXTERNAL_CONTENT_URI, cv)
                ?: return false
            cr.openOutputStream(uri)?.use { it.write(bytes) }
            true
        }.getOrDefault(false)
    }

    fun deleteMessage(msgId: String): Boolean {
        return runCatching {
            when {
                msgId.startsWith("sms:") -> {
                    val id = msgId.removePrefix("sms:")
                    cr.delete(Uri.withAppendedPath(Telephony.Sms.CONTENT_URI, id), null, null) > 0
                }
                msgId.startsWith("mms:") -> {
                    val id = msgId.removePrefix("mms:")
                    cr.delete(Uri.withAppendedPath(Telephony.Mms.CONTENT_URI, id), null, null) > 0
                }
                else -> false
            }
        }.getOrDefault(false)
    }

    fun deleteThread(threadId: Long): Boolean {
        return runCatching {
            cr.delete(Telephony.Sms.CONTENT_URI, "thread_id = ?", arrayOf(threadId.toString()))
            cr.delete(Telephony.Mms.CONTENT_URI, "thread_id = ?", arrayOf(threadId.toString()))
            true
        }.getOrDefault(false)
    }

    // --- Notifications ---

    private fun loadUnreadIncomingForNotification(
        threadId: Long,
        contacts: Map<String, String>,
        limit: Int = 8,
    ): List<Triple<String, String, Long>> {
        if (!hasSmsPermissions()) return emptyList()
        val items = ArrayList<Triple<String, String, Long>>()
        runCatching {
            cr.query(
                Telephony.Sms.CONTENT_URI,
                arrayOf("address", "body", "date"),
                "thread_id = ? AND read = 0 AND type = ${Telephony.Sms.MESSAGE_TYPE_INBOX}",
                arrayOf(threadId.toString()),
                "date DESC LIMIT $limit",
            )?.use { c ->
                while (c.moveToNext()) {
                    val addr = c.getString(0).orEmpty()
                    val text = c.getString(1).orEmpty().ifBlank { context.getString(R.string.app_new_message) }
                    val ts = c.getLong(2)
                    items.add(Triple(resolveDisplayName(addr, contacts), text, ts))
                }
            }
        }
        runCatching {
            cr.query(
                Telephony.Mms.CONTENT_URI,
                arrayOf("_id", "date"),
                "thread_id = ? AND read = 0 AND msg_box = ${Telephony.Mms.MESSAGE_BOX_INBOX}",
                arrayOf(threadId.toString()),
                "date DESC LIMIT $limit",
            )?.use { c ->
                while (c.moveToNext()) {
                    val mmsId = c.getLong(0)
                    val ts = c.getLong(1) * 1000L
                    val fromAddr = loadMmsSender(mmsId).orEmpty()
                    val (body, atts) = loadMmsParts(mmsId)
                    val preview = when {
                        body.isNotBlank() -> body.trim()
                        atts.any { it.mimeType.startsWith("image/") } -> context.getString(R.string.app_photo_message)
                        atts.isNotEmpty() -> context.getString(R.string.app_attachment)
                        else -> context.getString(R.string.app_new_message)
                    }
                    items.add(Triple(resolveDisplayName(fromAddr, contacts), preview, ts))
                }
            }
        }
        return items.sortedBy { it.third }.takeLast(limit)
    }

    fun postIncomingNotification(
        threadId: Long,
        sender: String,
        body: String,
        conversationTitle: String? = null,
        isGroup: Boolean = false,
        timestampMs: Long = System.currentTimeMillis(),
    ) {
        if (!prefs.getBoolean(SkrivApp.KEY_NOTIFICATIONS, true)) return
        if (getLocalFlags(threadId).muted) return
        if (SkrivApp.activeForegroundThreadId == threadId) return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(context, android.Manifest.permission.POST_NOTIFICATIONS)
            != PackageManager.PERMISSION_GRANTED
        ) {
            return
        }
        val nm = NotificationManagerCompat.from(context)
        if (!nm.areNotificationsEnabled()) return
        val contacts = contactLookupMap()
        val senderName = resolveDisplayName(sender, contacts)
        val displayBody = body.ifBlank { context.getString(R.string.app_new_message) }
        val openIntent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            putExtra("open_thread_id", threadId)
        }
        val pi = PendingIntent.getActivity(
            context,
            threadId.toInt(),
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val unreadItems = loadUnreadIncomingForNotification(threadId, contacts)
            .ifEmpty { listOf(Triple(senderName, displayBody, timestampMs)) }
        val latestTs = unreadItems.maxOfOrNull { it.third } ?: timestampMs

        val me = Person.Builder().setName(context.getString(R.string.app_you)).build()
        val style = NotificationCompat.MessagingStyle(me)
            .setGroupConversation(isGroup)
        if (isGroup && !conversationTitle.isNullOrBlank()) {
            style.setConversationTitle(conversationTitle)
        }

        val personsByName = LinkedHashMap<String, Person>()
        for ((name, text, ts) in unreadItems) {
            val person = personsByName.getOrPut(name) {
                Person.Builder().setName(name).build()
            }
            style.addMessage(text, ts, person)
        }

        val builder = NotificationCompat.Builder(context, SkrivApp.CHANNEL_MESSAGES)
            .setSmallIcon(R.drawable.ic_notif_skriv)
            .setStyle(style)
            .setNumber(unreadItems.size)
            .setWhen(latestTs)
            .setShowWhen(true)
            .setAutoCancel(true)
            .setContentIntent(pi)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setDefaults(NotificationCompat.DEFAULT_ALL)
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)
        for (person in personsByName.values) {
            builder.addPerson(person)
        }
        nm.notify(threadId.toInt(), builder.build())
    }

    // --- FFI Snapshot Builders for Iroh Desktop Sync ---

    fun buildFfiSnapshot(): Triple<List<FfiThreadSummary>, List<FfiMessage>, List<FfiContact>> {
        val threads = loadThreads()
        val ffiThreads = threads.map { t ->
            val flags = getLocalFlags(t.id)
            FfiThreadSummary(
                id = t.id,
                recipients = t.recipients,
                displayName = t.title,
                snippet = t.snippet,
                lastMsgMs = t.lastMsgMs,
                unreadCount = t.unreadCount,
                isGroup = t.isGroup,
                pinned = flags.pinned,
                muted = flags.muted,
                archived = flags.archived,
                readUpToMs = if (t.unreadCount == 0) t.lastMsgMs else 0L,
                updatedAtMs = flags.updatedAtMs.coerceAtLeast(t.lastMsgMs),
            )
        }
        val ffiMessages = ArrayList<FfiMessage>()
        val maxTotalMessages = 15_000
        for ((index, t) in threads.take(150).withIndex()) {
            if (ffiMessages.size >= maxTotalMessages) break
            val perThreadLimit = if (index < 30) 400 else 150
            val singleRecip = if (!t.isGroup) t.recipients.firstOrNull() else null
            for (m in loadMessages(t.id, limit = perThreadLimit, isGroupHint = t.isGroup, singleRecipientHint = singleRecip)) {
                ffiMessages.add(m.toFfi())
                if (ffiMessages.size >= maxTotalMessages) break
            }
        }
        val ffiContacts = loadContacts().map { c ->
            FfiContact(
                phoneNormalized = c.phoneNormalized,
                phoneDisplay = c.phoneDisplay,
                name = c.name,
                lookupKey = c.phoneNormalized,
            )
        }
        return Triple(ffiThreads, ffiMessages, ffiContacts)
    }

    fun compressImageForMms(raw: ByteArray, maxBytes: Int = 550_000): ByteArray {
        val bmp = BitmapFactory.decodeByteArray(raw, 0, raw.size) ?: return raw
        val maxDim = 1280
        val scale = minOf(1f, maxDim.toFloat() / maxOf(bmp.width, bmp.height).coerceAtLeast(1))
        val scaled = if (scale < 1f) {
            Bitmap.createScaledBitmap(
                bmp,
                (bmp.width * scale).toInt().coerceAtLeast(1),
                (bmp.height * scale).toInt().coerceAtLeast(1),
                true,
            )
        } else {
            bmp
        }
        var quality = 85
        var outBytes: ByteArray
        do {
            val baos = ByteArrayOutputStream()
            scaled.compress(Bitmap.CompressFormat.JPEG, quality, baos)
            outBytes = baos.toByteArray()
            quality -= 12
        } while (outBytes.size > maxBytes && quality >= 30)
        return outBytes
    }

    companion object {
        private const val TAG = "SkrivTelephony"
    }
}

fun UiMessage.toFfi(): FfiMessage = FfiMessage(
    id = id,
    threadId = threadId,
    clientMsgId = null,
    sender = sender,
    senderName = senderName,
    body = body,
    timestampMs = timestampMs,
    incoming = incoming,
    isMms = isMms,
    status = when (status) {
        UiMessageStatus.Sending -> 0
        UiMessageStatus.Sent -> 1
        UiMessageStatus.Delivered -> 2
        UiMessageStatus.Failed -> 3
        UiMessageStatus.Received -> 4
    },
    errorDetail = null,
    attachments = attachments.map {
        FfiAttachmentMeta(
            partId = it.partId,
            mimeType = it.mimeType,
            filename = it.filename,
            sizeBytes = it.sizeBytes,
            width = null,
            height = null,
        )
    },
    subscriptionId = -1,
)

object PhoneUtils {
    fun normalize(raw: String): String {
        val trimmed = raw.trim()
        val hasPlus = trimmed.startsWith("+")
        val digits = trimmed.filter { it.isDigit() }
        if (digits.isEmpty()) return trimmed
        return if (hasPlus) "+$digits" else if (digits.length == 10) "+1$digits" else digits
    }

    fun last10(normalized: String): String {
        val d = normalized.filter { it.isDigit() }
        return if (d.length > 10) d.takeLast(10) else d
    }

    fun formatShortTime(tsMs: Long): String {
        if (tsMs <= 0L) return ""
        val now = Calendar.getInstance()
        val then = Calendar.getInstance().apply { timeInMillis = tsMs }
        return if (now.get(Calendar.YEAR) == then.get(Calendar.YEAR) &&
            now.get(Calendar.DAY_OF_YEAR) == then.get(Calendar.DAY_OF_YEAR)
        ) {
            SimpleDateFormat("HH:mm", Locale.getDefault()).format(Date(tsMs))
        } else {
            SimpleDateFormat("MMM d", Locale.getDefault()).format(Date(tsMs))
        }
    }

    fun formatClock(tsMs: Long): String =
        if (tsMs <= 0L) "" else SimpleDateFormat("HH:mm", Locale.getDefault()).format(Date(tsMs))

    fun formatDateHeader(tsMs: Long): String =
        if (tsMs <= 0L) "" else SimpleDateFormat("EEE, MMM d", Locale.getDefault()).format(Date(tsMs))
}
