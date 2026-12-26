/*
name: Kept options check
description: Checks what turu.swf now keeps applied itself (version 7-8): Infinite Range's skill ranges (and their own given back when it's off) and Lite's untarget settings; logs MATCH or DIFF for each.
*/
import { bot } from "turu";

export default function main(): void {
    const same = (label: string, have: unknown, want: unknown): void => {
        const ok = JSON.stringify(have) === JSON.stringify(want);
        bot.log(`${ok ? "MATCH" : "DIFF "} ${label}: ${JSON.stringify(have)}${ok ? "" : ` (want ${JSON.stringify(want)})`}`);
    };
    const ranges = (): unknown[] => {
        const out: unknown[] = [];
        for (let i = 0; i < 6; i++) {
            out.push(bot.flash.get(`world.actions.active.${i}.range`));
        }
        return out;
    };

    bot.options.infiniteRange = false;
    bot.sleep(1000);
    const before = ranges();
    bot.log(`ranges before: ${JSON.stringify(before)}`);
    bot.options.infiniteRange = true;
    // The options pass switches the module on (every 250 ms); turu.swf applies it at once.
    bot.sleep(1500);
    // (An empty potion slot has none.)
    const on = ranges().filter((r) => r !== null && r !== undefined);
    same("every skill reaches across the map", on.every((r) => r === 20000) && on.length > 0, true);

    // The game puts its own range back on a skill (as a class change does); turu.swf keeps
    // reapplying it every 100 ms. (299: no skill's own, so it's seen to come back below.)
    bot.flash.set("world.actions.active.1.range", 299);
    bot.sleep(500);
    same("kept after the game resets one", bot.flash.get("world.actions.active.1.range"), 20000);

    same("Lite untarget self", bot.flash.get("litePreference.data.bUntargetSelf"), true);
    same("Lite untarget dead", bot.flash.get("litePreference.data.bUntargetDead"), true);

    bot.options.infiniteRange = false;
    bot.sleep(1000);
    same("each skill's own range is back when it's off", ranges(), before.map((r, i) => (i === 1 ? 299 : r)));
    bot.flash.set("world.actions.active.1.range", before[1] as number);
}
