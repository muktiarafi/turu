package com.muktiarafi.turu

import com.muktiarafi.turu.models.Api
import com.muktiarafi.turu.models.CockpitChatReq
import com.muktiarafi.turu.models.CockpitEquipReq
import com.muktiarafi.turu.models.CockpitJoinReq
import com.muktiarafi.turu.models.CockpitJumpReq
import com.muktiarafi.turu.models.CockpitLayout
import com.muktiarafi.turu.models.CockpitLoadoutScope
import com.muktiarafi.turu.models.CockpitOptionReq
import com.muktiarafi.turu.models.CockpitOutcome
import com.muktiarafi.turu.models.CockpitOutcomeArea
import com.muktiarafi.turu.models.CockpitPane
import com.muktiarafi.turu.models.CockpitPaneReq
import com.muktiarafi.turu.models.CockpitQuestCompleteReq
import com.muktiarafi.turu.models.CockpitSaveLoadoutReq
import com.muktiarafi.turu.models.CockpitTarget
import com.muktiarafi.turu.models.CockpitTone
import com.muktiarafi.turu.models.CockpitVaultContainer
import com.muktiarafi.turu.models.CockpitVaultItem
import com.muktiarafi.turu.models.CockpitVaultItemReq
import com.muktiarafi.turu.models.CockpitVaultSearchReq
import com.muktiarafi.turu.models.CockpitVaultTab
import com.muktiarafi.turu.models.CockpitVitals
import com.muktiarafi.turu.models.HeadlessCockpitAct
import com.muktiarafi.turu.models.HeadlessCockpitView
import com.muktiarafi.turu.models.SlotMode
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class HeadlessCockpitTest {
    private val json = Json { ignoreUnknownKeys = true }

    @Test
    fun sampleViewDecodesCleanly() {
        val samples = File(System.getProperty("turu.samples") ?: error("no turu.samples: run through Gradle"))
        val file = File(samples, "${Api.headlessCockpit.name}.json")
        assertTrue("headless-cockpit sample exists", file.exists())
        val envelope = json.parseToJsonElement(file.readText()).jsonObject
        val view: HeadlessCockpitView = json.decodeFromJsonElement(Api.headlessCockpit.view!!, envelope["view"]!!)
        assertEquals(CockpitPane.OVERVIEW, view.pane)
        assertEquals(CockpitLayout.NARROW, view.layout)
    }

    @Test
    fun allThirtyOneActionsSerializeWithExpectedKebabCaseTags() {
        fun encode(act: HeadlessCockpitAct): JsonObject =
            json.parseToJsonElement(json.encodeToString(Api.headlessCockpit.act, act)).jsonObject

        val unitActions = listOf(
            HeadlessCockpitAct.refresh to "refresh",
            HeadlessCockpitAct.clear_outcome to "clear-outcome",
            HeadlessCockpitAct.log_in to "log-in",
            HeadlessCockpitAct.relogin to "relogin",
            HeadlessCockpitAct.log_out to "log-out",
            HeadlessCockpitAct.show_game to "show-game",
            HeadlessCockpitAct.script_start to "script-start",
            HeadlessCockpitAct.script_pause to "script-pause",
            HeadlessCockpitAct.script_resume to "script-resume",
            HeadlessCockpitAct.script_stop to "script-stop",
            HeadlessCockpitAct.go_home to "go-home",
            HeadlessCockpitAct.rest to "rest",
            HeadlessCockpitAct.auto_attack to "auto-attack",
            HeadlessCockpitAct.auto_hunt to "auto-hunt",
            HeadlessCockpitAct.auto_stop to "auto-stop",
            HeadlessCockpitAct.attack_any to "attack-any",
            HeadlessCockpitAct.cancel_target to "cancel-target",
            HeadlessCockpitAct.leave_combat to "leave-combat",
            HeadlessCockpitAct.mark_chat_read to "mark-chat-read",
            HeadlessCockpitAct.pickup_all_drops to "pickup-all-drops",
            HeadlessCockpitAct.reject_all_drops to "reject-all-drops",
            HeadlessCockpitAct.dismiss_loadout_overwrite to "dismiss-loadout-overwrite",
        )
        for ((act, expectedTag) in unitActions) {
            assertEquals(expectedTag, encode(act)["action"]!!.jsonPrimitive.content)
        }

        val setPane = encode(HeadlessCockpitAct.set_pane(CockpitPaneReq(CockpitPane.COMBAT, CockpitLayout.NARROW)))
        assertEquals("set-pane", setPane["action"]!!.jsonPrimitive.content)
        assertEquals("combat", setPane["pane"]!!.jsonPrimitive.content)
        assertEquals("narrow", setPane["layout"]!!.jsonPrimitive.content)

        val setVisible = encode(HeadlessCockpitAct.set_visible(true))
        assertEquals("set-visible", setVisible["action"]!!.jsonPrimitive.content)
        assertTrue(setVisible["visible"]!!.jsonPrimitive.boolean)

        val join = encode(HeadlessCockpitAct.join_map(CockpitJoinReq("battleon-1", "", "")))
        assertEquals("join-map", join["action"]!!.jsonPrimitive.content)
        assertEquals("battleon-1", join["map"]!!.jsonPrimitive.content)

        val jump = encode(HeadlessCockpitAct.jump_cell(CockpitJumpReq("Enter", "Spawn")))
        assertEquals("jump-cell", jump["action"]!!.jsonPrimitive.content)
        assertEquals("Enter", jump["cell"]!!.jsonPrimitive.content)
        assertEquals("Spawn", jump["pad"]!!.jsonPrimitive.content)

        val attackMonster = encode(HeadlessCockpitAct.attack_monster(7L))
        assertEquals("attack-monster", attackMonster["action"]!!.jsonPrimitive.content)
        assertEquals(7L, attackMonster["id"]!!.jsonPrimitive.long)

        val skill = encode(HeadlessCockpitAct.use_skill(3L))
        assertEquals("use-skill", skill["action"]!!.jsonPrimitive.content)
        assertEquals(3L, skill["slot"]!!.jsonPrimitive.long)

        val chat = encode(HeadlessCockpitAct.send_chat(CockpitChatReq("whisper", "Questwalker", "hi")))
        assertEquals("send-chat", chat["action"]!!.jsonPrimitive.content)
        assertEquals("whisper", chat["channel"]!!.jsonPrimitive.content)
        assertEquals("Questwalker", chat["to"]!!.jsonPrimitive.content)

        val pickupDrop = encode(HeadlessCockpitAct.pickup_drop(4242L))
        assertEquals("pickup-drop", pickupDrop["action"]!!.jsonPrimitive.content)
        assertEquals(4242L, pickupDrop["id"]!!.jsonPrimitive.long)

        val quest = encode(HeadlessCockpitAct.complete_quest(CockpitQuestCompleteReq(2098L, 456L)))
        assertEquals("complete-quest", quest["action"]!!.jsonPrimitive.content)
        assertEquals(2098L, quest["id"]!!.jsonPrimitive.long)
        assertEquals(456L, quest["reward"]!!.jsonPrimitive.long)

        val option = encode(HeadlessCockpitAct.set_option(CockpitOptionReq("private_rooms", false, true)))
        assertEquals("set-option", option["action"]!!.jsonPrimitive.content)
        assertEquals("private_rooms", option["key"]!!.jsonPrimitive.content)
        assertFalse(option["on"]!!.jsonPrimitive.boolean)
        assertTrue(option["confirmed"]!!.jsonPrimitive.boolean)

        val equip = encode(HeadlessCockpitAct.equip_loadout(CockpitEquipReq("account:Farm", true)))
        assertEquals("equip-loadout", equip["action"]!!.jsonPrimitive.content)
        assertEquals("account:Farm", equip["id"]!!.jsonPrimitive.content)
        assertTrue(equip["stop"]!!.jsonPrimitive.boolean)

        val vaultTab = encode(HeadlessCockpitAct.set_vault_tab(CockpitVaultTab.BANK))
        assertEquals("set-vault-tab", vaultTab["action"]!!.jsonPrimitive.content)
        assertEquals("bank", vaultTab["tab"]!!.jsonPrimitive.content)

        val vaultSearch = encode(
            HeadlessCockpitAct.set_vault_search(CockpitVaultSearchReq(CockpitVaultContainer.BANK, "dauntless")),
        )
        assertEquals("set-vault-search", vaultSearch["action"]!!.jsonPrimitive.content)
        assertEquals("bank", vaultSearch["container"]!!.jsonPrimitive.content)
        assertEquals("dauntless", vaultSearch["query"]!!.jsonPrimitive.content)

        val refreshVault = encode(HeadlessCockpitAct.refresh_vault(CockpitVaultContainer.BAG))
        assertEquals("refresh-vault", refreshVault["action"]!!.jsonPrimitive.content)
        assertEquals("bag", refreshVault["container"]!!.jsonPrimitive.content)

        val loadBank = encode(HeadlessCockpitAct.load_bank(stop = true))
        assertEquals("load-bank", loadBank["action"]!!.jsonPrimitive.content)
        assertTrue(loadBank["stop"]!!.jsonPrimitive.boolean)

        val equipItem = encode(
            HeadlessCockpitAct.equip_item(CockpitVaultItemReq(CockpitVaultContainer.BANK, 42L, "NSoD", stop = false)),
        )
        assertEquals("equip-item", equipItem["action"]!!.jsonPrimitive.content)
        assertEquals("bank", equipItem["container"]!!.jsonPrimitive.content)
        assertEquals(42L, equipItem["id"]!!.jsonPrimitive.long)

        val toBank = encode(
            HeadlessCockpitAct.move_item_to_bank(CockpitVaultItemReq(CockpitVaultContainer.BAG, 77L, "Cape", stop = true)),
        )
        assertEquals("move-item-to-bank", toBank["action"]!!.jsonPrimitive.content)
        assertEquals(77L, toBank["id"]!!.jsonPrimitive.long)

        val toBag = encode(
            HeadlessCockpitAct.move_item_to_bag(CockpitVaultItemReq(CockpitVaultContainer.BANK, 77L, "Cape", stop = false)),
        )
        assertEquals("move-item-to-bag", toBag["action"]!!.jsonPrimitive.content)

        val acMisc = encode(HeadlessCockpitAct.deposit_ac_misc(stop = false))
        assertEquals("deposit-ac-misc", acMisc["action"]!!.jsonPrimitive.content)

        val saveLoadout = encode(
            HeadlessCockpitAct.save_loadout(CockpitSaveLoadoutReq("Boss", CockpitLoadoutScope.ARMY, replace = true)),
        )
        assertEquals("save-loadout", saveLoadout["action"]!!.jsonPrimitive.content)
        assertEquals("Boss", saveLoadout["name"]!!.jsonPrimitive.content)
        assertEquals("army", saveLoadout["scope"]!!.jsonPrimitive.content)
        assertTrue(saveLoadout["replace"]!!.jsonPrimitive.boolean)
    }

    @Test
    fun everyPaneAndVaultTabHasItsOwnCockpitTab() {
        for (tab in CockpitTab.entries) {
            assertEquals(tab, CockpitTab.of(tab.pane, tab.vault ?: CockpitVaultTab.BANK))
        }
        for (vaultTab in CockpitVaultTab.entries) {
            assertEquals(vaultTab, CockpitTab.of(CockpitPane.VAULT, vaultTab).vault)
        }
        assertEquals(CockpitTab.OPTIONS, CockpitTab.of(CockpitPane.OPTIONS, CockpitVaultTab.OPTIONS))
    }

    @Test
    fun androidPaneNormalizationAndImeCollapseRules() {
        assertEquals(CockpitPane.VAULT, normalizeAndroidPane(CockpitPane.OPTIONS))
        assertEquals(CockpitPane.COMBAT, normalizeAndroidPane(CockpitPane.COMBAT))

        assertFalse(shouldCollapseHeaderForIme(imeVisible = false, pane = CockpitPane.CHAT, mapFieldFocused = false))
        assertTrue(shouldCollapseHeaderForIme(imeVisible = true, pane = CockpitPane.CHAT, mapFieldFocused = false))
        assertTrue(shouldCollapseHeaderForIme(imeVisible = true, pane = CockpitPane.OVERVIEW, mapFieldFocused = true))
        assertFalse(shouldCollapseHeaderForIme(imeVisible = true, pane = CockpitPane.OVERVIEW, mapFieldFocused = false))
        assertFalse(shouldCollapseHeaderForIme(imeVisible = true, pane = CockpitPane.COMBAT, mapFieldFocused = false))
        assertTrue(
            shouldCollapseHeaderForIme(
                imeVisible = true,
                pane = CockpitPane.VAULT,
                mapFieldFocused = false,
                vaultFieldFocused = true,
            ),
        )
        assertFalse(
            shouldCollapseHeaderForIme(
                imeVisible = true,
                pane = CockpitPane.VAULT,
                mapFieldFocused = false,
                vaultFieldFocused = false,
            ),
        )
    }

    @Test
    fun vaultCategoryAndEnhancementSearchFilterItemsAccurately() {
        val weapon = CockpitVaultItem(
            id = 42L,
            name = "Necrotic Sword of Doom",
            category = "Sword",
            slot = "Weapon",
            quantity = 1L,
            maxStack = 1L,
            enhancementLevel = 100L,
            enhancement = "Dauntless",
            enhancementLabel = "Lv 100 Dauntless",
            equipped = false,
            ac = true,
            member = false,
            bankable = true,
            bankDisabledReason = "",
        )
        val cls = CockpitVaultItem(
            id = 10L,
            name = "Legion Revenant",
            category = "Class",
            slot = "Class",
            quantity = 1L,
            maxStack = 1L,
            enhancementLevel = 100L,
            enhancement = "Wizard",
            enhancementLabel = "Lv 100 Wizard",
            equipped = true,
            ac = true,
            member = false,
            bankable = false,
            bankDisabledReason = "Equipped: put something else on first",
        )
        assertTrue(AndroidVaultCategory.WEARABLE.matches(weapon))
        assertTrue(AndroidVaultCategory.WEAPON.matches(weapon))
        assertFalse(AndroidVaultCategory.GEAR.matches(weapon))
        assertTrue(AndroidVaultCategory.AC.matches(weapon))
        assertFalse(AndroidVaultCategory.EQUIPPED.matches(weapon))
        assertTrue(AndroidVaultCategory.CLASS.matches(cls))
        assertTrue(AndroidVaultCategory.EQUIPPED.matches(cls))
        assertFalse(AndroidVaultCategory.BANK_PREVIEW.contains(AndroidVaultCategory.AC))
        assertTrue(AndroidVaultCategory.BANK.contains(AndroidVaultCategory.AC))

        assertTrue(vaultItemMatchesSearch(weapon, "dauntless"))
        assertTrue(vaultItemMatchesSearch(weapon, "Lv 100 Dauntless"))
        assertTrue(vaultItemMatchesSearch(weapon, "Sword"))
        assertTrue(vaultItemMatchesSearch(weapon, "42"))
        assertTrue(vaultItemMatchesSearch(weapon, "necrotic"))
        assertFalse(vaultItemMatchesSearch(weapon, "vainglory"))
    }

    @Test
    fun visibleClientErrorDeduplicatesOutcomeAndRespectsStreamerMode() {
        val outcome = CockpitOutcome(CockpitOutcomeArea.MOVE, "Enter a map name first", CockpitTone.WARNING)
        assertNull(visibleClientError("Enter a map name first", outcome, streamer = false))
        assertEquals("The tab didn't respond", visibleClientError("The tab didn't respond", outcome, streamer = false))

        // Streamer Mode suppresses raw HTTP errors when an outcome already explains the result,
        // and sanitizes any unmasked non-transport text.
        assertNull(visibleClientError("Join failed: battleon-99999", outcome, streamer = true))
        assertEquals("Action failed", visibleClientError("Join failed: battleon-99999", null, streamer = true))
        assertEquals("The tab didn't respond", visibleClientError("The tab didn't respond", null, streamer = true))
        assertEquals(
            "This tab is still starting up",
            visibleClientError("This tab is still starting up", null, streamer = true),
        )
    }

    @Test
    fun panelTracksPerTabPanesPrunesClosedTabsAndReportsStartingState() {
        val panel = HeadlessCockpitPanel()
        val tab1 = ShellTab(1, "Questwalker", busy = false, waits = null, down = "starting", mode = SlotMode.PROTOCOL, headlessMode = true)
        val tab2 = ShellTab(2, "Alt", busy = false, waits = null, down = "starting", mode = SlotMode.HEADLESS, headlessMode = true)

        panel.follow(tab1)
        assertEquals(CockpitPane.OVERVIEW, panel.activePane)
        assertEquals(CockpitVaultTab.DROPSQUESTS, panel.activeVaultTab)
        panel.selectPane(CockpitPane.OPTIONS)
        assertEquals(CockpitPane.VAULT, panel.activePane)
        panel.selectVaultTab(CockpitVaultTab.BANK)
        assertEquals(CockpitVaultTab.BANK, panel.activeVaultTab)

        panel.act(HeadlessCockpitAct.refresh)
        assertEquals("This tab is still starting up", panel.error)
        panel.clearError()
        assertNull(panel.error)

        panel.follow(tab2)
        assertEquals(CockpitPane.OVERVIEW, panel.activePane)
        assertEquals(CockpitVaultTab.DROPSQUESTS, panel.activeVaultTab)
        panel.follow(tab1)
        assertEquals(CockpitPane.VAULT, panel.activePane)
        assertEquals(CockpitVaultTab.BANK, panel.activeVaultTab)

        // Closing tab 1 and reusing slot ID 1 starts cleanly on Overview / Drops & Quests.
        panel.retainTabs(setOf(2))
        panel.follow(tab2)
        panel.follow(tab1)
        assertEquals(CockpitPane.OVERVIEW, panel.activePane)
        assertEquals(CockpitVaultTab.DROPSQUESTS, panel.activeVaultTab)
    }

    @Test
    fun travelAndChatHelpersMatchDesktopBehavior() {
        assertEquals("", sanitizeChannelForSend("zone"))
        assertEquals("party", sanitizeChannelForSend("party"))
        assertEquals("guild", sanitizeChannelForSend("guild"))
        assertEquals("whisper", sanitizeChannelForSend("whisper"))

        assertEquals("Spawn", resolveJumpPad("Enter", "", "Left"))
        assertEquals("Center", resolveJumpPad("Enter", "Center", "Left"))
        assertEquals("Right", resolveJumpPad("r2", "", "Right"))
        assertEquals("Left", resolveJumpPad("r2", "", ""))
    }

    @Test
    fun formattingRespectsCompactNumbersAndStreamerMode() {
        assertEquals("0", formatCompactNumber(0))
        assertEquals("-12.5k", formatCompactNumber(-12_500))
        assertEquals("9,999", formatCompactNumber(9_999))
        assertEquals("10.0k", formatCompactNumber(10_000))
        assertEquals("1.5M", formatCompactNumber(1_500_000))
        assertEquals("2.3B", formatCompactNumber(2_300_000_000))
        assertEquals("3,200/3,450", formatHpPair(3200, 3450))
        assertEquals("12.5k/100.0k", formatHpPair(12_500, 100_000))
        assertEquals("420", formatHpPair(420, 0))

        val vitals = CockpitVitals(
            hp = 3200,
            hpMax = 3450,
            mp = 100,
            mpMax = 100,
            inCombat = true,
            level = 100,
            gold = 4_250_000,
            coins = 1_200,
            xp = 0,
            className = "Legion Revenant",
            classRank = 10,
            server = "Twig",
            map = "battleon-12345",
            cell = "Enter",
            pad = "Spawn",
            target = CockpitTarget("Slime", 450, 1000),
            pendingDropsCount = 2u,
            activeQuestsCount = 1u,
            unreadChatCount = 3u,
        )
        assertEquals("battleon-12345 · Enter (Spawn) · Twig", formatLocation(vitals))
        assertEquals("Legion Revenant R10 · Lv 100 · 4.3Mg · 1,200 AC", formatClassAndEconomy(vitals, streamer = false))
        assertEquals("Legion Revenant R10 · Lv 100", formatClassAndEconomy(vitals, streamer = true))
    }
}
