package turu.host {
import flash.display.DisplayObject;
import flash.display.DisplayObjectContainer;
import flash.display.MovieClip;
import flash.media.SoundMixer;
import flash.utils.Dictionary;
import flash.utils.getTimer;

/**
 * The game-side options and modules (docs/VIBESKUA_SPEC.md, "World" and "Modules"):
 * `disableDeathAd`, `killLag`, `skipCutscenes`, and the modules `modEnable`/`modDisable` turn
 * on: Hide Players (other avatars hidden), Disable FX (avatars' effects off: the game plays one
 * only while an avatar's `pMC.spFX` is set), Disable Collisions (`world.arrSolid`, the walls,
 * emptied), and Turu's own Infinite Range, Untarget Lite (Lite's untarget-self and
 * untarget-dead on), Skip Cutscenes (checked on every frame: cancels a pending `world.cHandle`
 * cutscene, clears `mcExtSWF` with timelines and audio stopped, shows the world again unless Lag
 * Killer is on, and runs any classic `world.map.objCutTarget` transfer), Lag Killer (the world
 * kept hidden), Streamer Mode (`Streamer`, checked on every frame), Magnetise (your target pulled
 * to you), Aggro Monsters (`world.aggroAllMon`), Aggro All Monsters (an `aggroMon` packet naming
 * every monster of the map) and Walk Speed (`keepWalkSpeed`: `world.WALKSPEED` kept at a speed),
 * which the engine did on every options pass before. Magnetise and the aggro modules act only
 * while you're logged in and alive, the aggro ones every 250 ms (the engine's pass, so the server
 * gets the packets as often as before). An enabled module is re-applied every 100 ms (new avatars, a new map), and turning it
 * off restores what it changed, which VibeSkua's Disable FX and Infinite Range don't.
 */
public class Options {
    private static const EVERY_MS:int = 100;
    /** The aggro modules' rate: the engine's options pass, which sent them before. */
    private static const AGGRO_EVERY_MS:int = 250;

    /** Returns the game, or null before it loads. */
    private var gameOf:Function;
    private var host:Host;
    private var hidePlayers:Boolean = false;
    private var disableFX:Boolean = false;
    private var disableCollisions:Boolean = false;
    /** Infinite Range: every skill reaches across the map (the game resets ranges on a class
     * change, so it's kept applied). */
    private var infiniteRange:Boolean = false;
    /** Infinite Range: each skill's own `range`, to give back. */
    private var savedRanges:Dictionary = new Dictionary(true);
    /** Lite's "untarget self" and "untarget dead" kept on, as Turu always wants them. */
    private var untargetLite:Boolean = false;
    /** Skip Cutscenes (a skipped cutscene leaves the world hidden: it's shown again unless Lag
     * Killer hides it). */
    private var skipCutscenesOn:Boolean = false;
    /** Lag Killer, as the module or `killLag` last set it: the world hidden, and kept so (the
     * game shows it again, after a cutscene for one). */
    private var lagKiller:Boolean = false;
    private var magnetise:Boolean = false;
    private var aggroMonsters:Boolean = false;
    private var aggroAllMonsters:Boolean = false;
    /** The walk speed kept, 0 when the game's own is left alone. */
    private var walkSpeed:int = 0;
    private var lastFrame:int = 0;
    private var lastAggro:int = 0;
    private var streamer:Streamer;
    /** Disable FX: each avatar MC's `spFX`, to give back. */
    private var savedFX:Dictionary = new Dictionary(true);
    /** Disable FX / Lag Killer: each world's original `showAnimations`, to give back. */
    private var savedShowAnimations:Dictionary = new Dictionary(true);
    /** Disable Collisions: the walls taken away, and the empty list put in their place. */
    private var savedSolid:Array;
    private var noSolid:Array = [];
    /** Skip Cutscenes: per-map cell already re-entered after cancelling `cHandle`, preventing a
     * per-frame `moveToCell` loop if a cell's frame script re-triggers `showCutscene` unguarded. */
    private var lastCancelCell:Dictionary = new Dictionary(true);

    public function Options(gameOf:Function, host:Host) {
        this.gameOf = gameOf;
        this.host = host;
        streamer = new Streamer(gameOf);
    }

    /** Registers the calls with `expose(name, fn, onThrow, quiet)`. */
    public function exposeWith(expose:Function):void {
        expose("disableDeathAd", disableDeathAd);
        expose("killLag", killLag);
        expose("skipCutscenes", skipCutscenes);
        expose("modEnable", modEnable);
        expose("modDisable", modDisable);
        expose("keepWalkSpeed", keepWalkSpeed);
    }

    private function get world():* {
        return gameOf().world;
    }

    private static function isOn(value:*):Boolean {
        return value === true || value == "true";
    }

    private function disableDeathAd(enable:*):void {
        var preference:* = gameOf().userPreference;
        preference.data.bDeathAd = !isOn(enable);
    }

    /** Lag Killer: the world isn't drawn. The `LagKiller` module does this and keeps it so. */
    private function killLag(enable:*):void {
        lagKiller = isOn(enable);
        if (!disableFX && !lagKiller) {
            restoreShowAnimations();
        }
        world.visible = !lagKiller;
        if (lagKiller) {
            apply();
        }
    }

    private function restoreShowAnimations():void {
        for (var w:* in savedShowAnimations) {
            try {
                w.showAnimations = savedShowAnimations[w];
            } catch (e:Error) {
            }
        }
        savedShowAnimations = new Dictionary(true);
    }

    /**
     * Takes the cutscene off (`mcExtSWF`'s children), stops its timelines and sound, shows the
     * game's interface again, and runs any classic post-cutscene transfer (`world.map.objCutTarget`)
     * that the removed cutscene SWF would have run at its end (doomvault's `initRoom` -> `r5`,
     * etc., which otherwise strands the player in a black staging cell). Also recovers an
     * in-flight or failed `loadExternalSWF` that already hid the interface and set `objCutTarget`
     * before anything reached `mcExtSWF`. A cutscene leaves the world hidden: with `showWorld`
     * (or by default when Lag Killer is off), a skipped one also shows the world again
     * (VibeSkua's stayed black until Lag Killer was toggled). Answers whether a cutscene was
     * skipped. The Skip Cutscenes module checks this on every frame.
     */
    private function skipCutscenes(showWorld:* = null):String {
        var game:* = gameOf();
        if (game == null) {
            return "false";
        }
        var w:* = game.world;
        var scenes:* = game.mcExtSWF;
        var show:Boolean = showWorld == null ? !lagKiller : isOn(showWorld);
        var skipped:Boolean = scenes != null && scenes.numChildren > 0;
        if (skipped) {
            clearExternalSWF(game, scenes, show);
            applyCutTarget(w);
        } else if (hasPendingCutTarget(w) && isInterfaceHidden(game)) {
            safeShowInterface(game);
            if (w != null && show) {
                w.visible = true;
            }
            applyCutTarget(w);
            skipped = true;
        } else {
            safeShowInterface(game);
        }
        return String(skipped);
    }

    /** Calls `game.showInterface()` without letting a missing `ui` abort cutscene recovery. */
    private static function safeShowInterface(game:*):void {
        try {
            game.showInterface();
        } catch (e:Error) {
        }
    }

    /** Whether the game's UI is hidden (`Game.loadExternalSWF` calls `hideInterface`). */
    private static function isInterfaceHidden(game:*):Boolean {
        try {
            return game.ui != null && game.ui.visible === false;
        } catch (e:Error) {
        }
        return false;
    }

    /** Whether `world.map.objCutTarget` holds an unconsumed transfer (`strMap != "Reset"`). */
    private static function hasPendingCutTarget(w:*):Boolean {
        if (w == null || w.map == null) {
            return false;
        }
        try {
            var target:* = w.map.objCutTarget;
            return target != null && target.strMap != "Reset";
        } catch (e:Error) {
        }
        return false;
    }

    /**
     * Clears `mcExtSWF` through the client's own `clearExternamSWF` (stopping detached cutscene
     * timelines and audio: a removed `MovieClip` keeps playing otherwise), with a manual fallback,
     * and restores `world.visible` only when `showWorld` is on (Lag Killer off).
     */
    private function clearExternalSWF(game:*, scenes:*, showWorld:Boolean):void {
        var w:* = game.world;
        var wasVisible:Boolean = w != null && w.visible;
        var cleared:Boolean = false;
        try {
            if (game.clearExternamSWF is Function) {
                game.clearExternamSWF();
                cleared = true;
            }
        } catch (e:Error) {
        }
        if (!cleared || scenes.numChildren > 0) {
            try {
                SoundMixer.stopAll();
            } catch (e:Error) {
            }
            while (scenes.numChildren > 0) {
                var child:DisplayObject = null;
                try {
                    child = scenes.removeChildAt(0);
                } catch (e:Error) {
                    break;
                }
                stopClipTree(child);
            }
            safeShowInterface(game);
        }
        if (w != null) {
            w.visible = showWorld ? true : (lagKiller ? false : wasVisible);
        }
    }

    /** Stops a `MovieClip` and every descendant `MovieClip` (fallback for `recursiveStopSafe`). */
    private static function stopClipTree(root:DisplayObject):void {
        if (root == null) {
            return;
        }
        var stack:Array = [root];
        while (stack.length > 0) {
            var cur:DisplayObject = stack.pop() as DisplayObject;
            var clip:MovieClip = cur as MovieClip;
            if (clip != null) {
                try {
                    clip.stop();
                } catch (e:Error) {
                }
            }
            var box:DisplayObjectContainer = cur as DisplayObjectContainer;
            if (box != null) {
                try {
                    var count:int = box.numChildren;
                    for (var i:int = 0; i < count; i++) {
                        try {
                            var child:DisplayObject = box.getChildAt(i);
                            if (child != null) {
                                stack.push(child);
                            }
                        } catch (e:Error) {
                        }
                    }
                } catch (e:Error) {
                }
            }
        }
    }

    /**
     * Runs the post-cutscene transfer a classic map recorded in `world.map.objCutTarget`
     * (doomvault's `initRoom` -> `r5`, `Enter`, `r7`, ..., death traps -> `Dead`, etc.), which
     * the removed cutscene SWF's `afterCutTransfer` would have run at its end.
     */
    private static function applyCutTarget(w:*):void {
        if (w == null || w.map == null) {
            return;
        }
        var target:*;
        var rawMap:*;
        var rawFrame:*;
        var rawPad:*;
        try {
            target = w.map.objCutTarget;
            if (target == null) {
                return;
            }
            rawMap = target.strMap;
            if (rawMap == "Reset") {
                return;
            }
            rawFrame = target.strFrame;
            rawPad = target.strPad;
            // Mark consumed first: `moveToCell` can run the destination cell's frame script
            // synchronously (which may set a new `objCutTarget`), and a throw must not leave it stuck.
            target.strMap = "Reset";
        } catch (e:Error) {
            return;
        }
        var destMap:String = rawMap != null ? String(rawMap) : "";
        var destFrame:String = rawFrame != null ? String(rawFrame) : "";
        var destPad:String = rawPad != null && String(rawPad) != "" ? String(rawPad) : "Spawn";
        try {
            if (destMap != "" && destMap != "None") {
                w.gotoTown(destMap, destFrame != "" ? destFrame : "Enter", destPad);
            } else if (destFrame != "") {
                w.moveToCell(destFrame, destPad);
            }
        } catch (e:Error) {
        }
    }

    /**
     * A map can ask for a cutscene (`world.cHandle.showCutscene`, lichwar's intro for one); while
     * it's pending the game holds back the monsters of the cells you enter until its overlay
     * appears, for up to 450 frames (~225 s at a hidden tab's 2 FPS). Skipping removes the
     * overlay, often before the game sees it, so those monsters stayed unattackable. This cancels
     * the pending cutscene (`cancel`, what its own end calls), clears its queued target, restores
     * the interface/world in case `loadExternalSWF` already hid them, and re-enters the cell if
     * the map has already loaded, which places the monsters. Re-entry is guarded per `(map, cell)`
     * so a cell whose frame script re-triggers `showCutscene` cannot loop `moveToCell`.
     */
    private function cancelPendingCutscene(game:*, w:*):void {
        var curFrame:String = w.strFrame != null ? String(w.strFrame) : "";
        if (w.map != null && lastCancelCell[w.map] !== undefined && lastCancelCell[w.map] != curFrame) {
            delete lastCancelCell[w.map];
        }
        var handle:* = w.cHandle;
        if (handle == null || !(handle.isPending is Function) || handle.isPending() !== true) {
            return;
        }
        if (handle.cancel is Function) {
            handle.cancel();
        }
        try {
            if (handle.setCutsceneTarget is Function) {
                handle.setCutsceneTarget("", "", "");
            }
        } catch (e:Error) {
        }
        safeShowInterface(game);
        if (!lagKiller) {
            w.visible = true;
        }
        var alreadyRetried:Boolean = w.map != null && lastCancelCell[w.map] == curFrame;
        if (!alreadyRetried && w.mapLoadInProgress !== true && curFrame != "" && w.strPad != null) {
            if (w.map != null) {
                lastCancelCell[w.map] = curFrame;
            }
            try {
                w.moveToCell(curFrame, w.strPad);
            } catch (e:Error) {
            }
            host.call("debug", ["Skip Cutscenes: cancelled the cutscene the game was waiting to show."]);
        } else if (!alreadyRetried) {
            host.call("debug", ["Skip Cutscenes: cancelled the cutscene the game was waiting to show."]);
        }
    }

    /** Per-frame Skip Cutscenes pass: cancel any pending `cHandle` first, then clear `mcExtSWF`
     * or an in-flight `objCutTarget` cutscene. */
    private function skipCutscenesTick():void {
        var game:* = gameOf();
        var w:* = game != null ? game.world : null;
        if (w == null) {
            return;
        }
        try {
            cancelPendingCutscene(game, w);
        } catch (e:Error) {
        }
        try {
            var scenes:* = game.mcExtSWF;
            if ((scenes != null && scenes.numChildren > 0) ||
                (hasPendingCutTarget(w) && isInterfaceHidden(game))) {
                skipCutscenes(!lagKiller);
            }
        } catch (e:Error) {
        }
    }

    private function modEnable(name:*):void {
        toggle(String(name), true);
    }

    private function modDisable(name:*):void {
        toggle(String(name), false);
    }

    /**
     * A module on or off. The quest window's two (`QuestItemRates`, `QuestRequirementWiki`) and
     * names Turu doesn't know (VibeSkua's C# also asks for `OptimizePlayers`) do nothing.
     */
    private function toggle(name:String, on:Boolean):void {
        switch (name) {
            case "HidePlayers":
                hidePlayers = on;
                if (!on) {
                    showPlayers();
                }
                break;
            case "DisableFX":
                disableFX = on;
                if (!on) {
                    restoreFX();
                }
                if (!disableFX && !lagKiller) {
                    restoreShowAnimations();
                }
                break;
            case "DisableCollisions":
                disableCollisions = on;
                if (!on) {
                    restoreSolid();
                }
                break;
            case "InfiniteRange":
                infiniteRange = on;
                if (!on) {
                    restoreRanges();
                }
                break;
            case "UntargetLite":
                untargetLite = on;
                break;
            case "SkipCutscenes":
                skipCutscenesOn = on;
                if (on) {
                    skipCutscenesTick();
                } else {
                    lastCancelCell = new Dictionary(true);
                }
                return;
            case "Magnetise":
                magnetise = on;
                break;
            case "AggroMonsters":
                aggroMonsters = on;
                break;
            case "AggroAllMonsters":
                aggroAllMonsters = on;
                break;
            case "StreamerMode":
                streamer.enabled = on;
                return;
            case "LagKiller":
                // Off shows the world again even when it wasn't on (a stopping script does that).
                lagKiller = on;
                if (!disableFX && !lagKiller) {
                    restoreShowAnimations();
                }
                if (!on && gameOf() != null && world != null) {
                    world.visible = true;
                }
                break;
        }
        if (on) {
            apply();
        }
    }

    /** Every frame (from `Main`): Streamer Mode and Skip Cutscenes on every frame, the other
     * enabled modules every 100 ms. */
    public function frame():void {
        if (streamer.enabled) {
            streamer.frame();
        }
        if (skipCutscenesOn) {
            skipCutscenesTick();
        }
        if (!hidePlayers && !disableFX && !disableCollisions && !infiniteRange && !untargetLite &&
            !lagKiller && !magnetise && !aggroMonsters && !aggroAllMonsters &&
            walkSpeed == 0) {
            return;
        }
        var now:int = getTimer();
        // `elapsed` is an int so the subtraction wraps back to the right gap when `getTimer()`
        // turns negative after ~24.8 days; a negative gap (the timer went back) applies too.
        var elapsed:int = now - lastFrame;
        if (elapsed < EVERY_MS && elapsed >= 0) {
            return;
        }
        lastFrame = now;
        apply();
    }

    private function apply():void {
        var w:* = gameOf() != null ? world : null;
        if (w == null) {
            return;
        }
        if (lagKiller && w.visible) {
            w.visible = false;
        }
        if (disableFX || lagKiller) {
            try {
                if (savedShowAnimations[w] === undefined) {
                    savedShowAnimations[w] = w.showAnimations;
                }
                if (w.showAnimations !== false) {
                    w.showAnimations = false;
                }
            } catch (e:Error) {
            }
        }
        if (infiniteRange) {
            try {
                var active:* = w.actions.active;
                for (var i:int = 0; active != null && i < 6; i++) {
                    if (active[i] != null && active[i].range != 20000) {
                        savedRanges[active[i]] = active[i].range;
                        active[i].range = 20000;
                    }
                }
            } catch (e:Error) {
            }
        }
        if (untargetLite) {
            try {
                var lite:* = gameOf().litePreference.data;
                if (lite.bUntargetSelf !== true) {
                    lite.bUntargetSelf = true;
                }
                if (lite.bUntargetDead !== true) {
                    lite.bUntargetDead = true;
                }
            } catch (e:Error) {
            }
        }
        if (hidePlayers || disableFX) {
            for each (var avatar:* in otherAvatars(w, disableFX)) {
                var mc:* = avatar.pMC;
                if (mc == null) {
                    continue;
                }
                if (hidePlayers && avatar !== w.myAvatar) {
                    mc.visible = false;
                }
                if (disableFX) {
                    if (mc.spFX != null) {
                        savedFX[mc] = mc.spFX;
                        mc.spFX = null;
                    }
                    try {
                        mc.clearSpFXQueue();
                    } catch (e:Error) {
                    }
                }
            }
        }
        if (walkSpeed > 0 && int(w.WALKSPEED) != walkSpeed) {
            w.WALKSPEED = walkSpeed;
        }
        if ((magnetise || aggroMonsters || aggroAllMonsters) && playing(w)) {
            if (magnetise) {
                try {
                    pullTarget(w);
                } catch (e:Error) {
                }
            }
            var now:int = getTimer();
            // An int, so it wraps with `getTimer()` (see `frame`).
            var sinceAggro:int = now - lastAggro;
            if ((aggroMonsters || aggroAllMonsters) && (sinceAggro >= AGGRO_EVERY_MS || sinceAggro < 0)) {
                lastAggro = now;
                if (aggroMonsters) {
                    try {
                        w.aggroAllMon();
                    } catch (e:Error) {
                    }
                }
                if (aggroAllMonsters) {
                    try {
                        aggroAll(w);
                    } catch (e:Error) {
                    }
                }
            }
        }
        if (disableCollisions && w.arrSolid !== noSolid) {
            savedSolid = w.arrSolid;
            noSolid = [];
            w.arrSolid = noSolid;
        }
    }

    /**
     * Walk Speed: `world.WALKSPEED` kept at `speed` (the game sets it again on a new map); 8, the
     * game's own, or less turns it off, setting 8 back if it was kept at another.
     */
    private function keepWalkSpeed(speed:*):void {
        var wanted:int = int(speed);
        var was:int = walkSpeed;
        walkSpeed = wanted > 0 && wanted != 8 ? wanted : 0;
        if (walkSpeed > 0) {
            apply();
        } else if (was > 0 && gameOf() != null && world != null) {
            world.WALKSPEED = 8;
        }
    }

    /** Logged in, and your avatar alive (the engine's options pass waits for that too). */
    private function playing(w:*):Boolean {
        var game:* = gameOf();
        if (game.sfc == null || game.sfc.isConnected != true || w.myAvatar == null) {
            return false;
        }
        var leaf:* = w.myAvatar.dataLeaf;
        return leaf != null && int(leaf.intState) > 0;
    }

    /** Magnetise: your target moves to you. */
    private static function pullTarget(w:*):void {
        var target:* = w.myAvatar.target;
        var me:* = w.myAvatar.pMC;
        if (target != null && target.pMC != null && me != null) {
            target.pMC.x = me.x;
            target.pMC.y = me.y;
        }
    }

    /** Aggro All Monsters: one `aggroMon` naming every monster of the map, by map ID. */
    private function aggroAll(w:*):void {
        var ids:Array = [];
        for each (var monster:* in w.monsters) {
            if (monster != null && monster.objData != null && monster.objData.MonMapID != null) {
                ids.push(monster.objData.MonMapID);
            }
        }
        if (ids.length > 0) {
            gameOf().sfc.sendString("%xt%zm%aggroMon%" + w.curRoom + "%" + ids.join("%") + "%");
        }
    }

    /** The avatars on the map: the others, and yours too when `withMine`. */
    private static function otherAvatars(w:*, withMine:Boolean):Array {
        var found:Array = [];
        for each (var avatar:* in w.avatars) {
            if (avatar != null && (withMine || avatar !== w.myAvatar)) {
                found.push(avatar);
            }
        }
        return found;
    }

    private function showPlayers():void {
        var w:* = world;
        for each (var avatar:* in otherAvatars(w, false)) {
            if (avatar.pMC != null) {
                avatar.pMC.visible = true;
            }
        }
    }

    private function restoreFX():void {
        for (var mc:* in savedFX) {
            if (mc.spFX == null) {
                mc.spFX = savedFX[mc];
            }
        }
        savedFX = new Dictionary(true);
    }

    /** Gives the skills their own ranges back (VibeSkua's keep reaching across the map until the
     * game sends them again, at a class change or a login). */
    private function restoreRanges():void {
        for (var skill:* in savedRanges) {
            // Another range: the game has set it since.
            if (skill.range != 20000) {
                continue;
            }
            if (savedRanges[skill] === undefined) {
                delete skill.range;
            } else {
                skill.range = savedRanges[skill];
            }
        }
        savedRanges = new Dictionary(true);
    }

    private function restoreSolid():void {
        var w:* = world;
        if (w.arrSolid === noSolid && savedSolid != null) {
            w.arrSolid = savedSolid;
        }
        savedSolid = null;
    }
}
}
