package turu.host {

/**
 * The game's packets for the bot, from its SmartFox client (`game.sfc`):
 *
 * - `pext`: every extension response, as JSON (`params.type`, `params.dataObj`).
 * - `packet`: every packet the client sends, read from SmartFox's debug messages, so `debug`
 *   is kept on (the game's own packet logger turns it off). SmartFox's client is sealed, so its
 *   sends can't be wrapped from here. On Ruffle the player reports the packets instead
 *   (docs/HOST_SWF_PROPOSAL.md, R5); this fallback stays available via `setPacketCapture(true)`.
 * - `connectionLost`.
 *
 * The client may make a new SmartFox client; [frame] follows it.
 *
 * `setPacketCapture(false)`: the player reports the packets itself (the Ruffle builds, R5), so
 * `debug` is left as the game sets it and `pext` and `packet` aren't sent; `connectionLost` still
 * is.
 */
public class Packets {
    private static const SENT:String = "[Sending - STR]: ";
    private static const SENT_GAME:String = "[Sending - STR]: %xt%zm%";
    /** SmartFox ends a sent message's debug line with its line break. */
    private static const LINE_END:RegExp = /[\r\n]+$/;

    private var host:Host;
    /** The SmartFox client listened to. */
    private var sfc:*;
    private var capture:Boolean = true;
    private var forcedDebug:Boolean = false;

    public function Packets(host:Host) {
        this.host = host;
    }

    /** `setPacketCapture(on)`: whether this SWF reports packets (off when the player does). */
    public function setCapture(on:*):void {
        capture = on === true || on == "true";
    }

    /** Each frame: listen to the game's SmartFox client, and keep its debug messages on. */
    public function frame(game:*):void {
        var now:* = game.sfc;
        if (now == null) {
            return;
        }
        if (now !== sfc) {
            listen(now);
        }
        if (capture) {
            if (!now.debug) {
                now.debug = true;
                forcedDebug = true;
            }
        } else if (forcedDebug && now.debug) {
            now.debug = false;
            forcedDebug = false;
        }
    }

    private function listen(next:*):void {
        if (sfc != null) {
            sfc.removeEventListener("onExtensionResponse", onExtension);
            sfc.removeEventListener("onConnectionLost", onConnectionLost);
            sfc.removeEventListener("onDebugMessage", onDebugMessage);
        }
        sfc = next;
        forcedDebug = false;
        sfc.addEventListener("onExtensionResponse", onExtension);
        sfc.addEventListener("onConnectionLost", onConnectionLost);
        sfc.addEventListener("onDebugMessage", onDebugMessage);
    }

    private function onExtension(event:Object):void {
        if (!capture) {
            return;
        }
        host.call("pext", [JSON.stringify({type: event.type, params: event.params})]);
    }

    private function onConnectionLost(event:Object):void {
        host.call("connectionLost", []);
    }

    private function onDebugMessage(event:Object):void {
        if (!capture) {
            return;
        }
        var message:String = String(event.params.message);
        if (message.indexOf(SENT_GAME) == 0) {
            host.call("packet", [message.substr(SENT.length).replace(LINE_END, "")]);
        }
    }
}
}
