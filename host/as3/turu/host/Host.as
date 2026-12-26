package turu.host {
import flash.display.DisplayObject;
import flash.display.Loader;
import flash.display.Stage;
import flash.display.StageScaleMode;
import flash.external.ExternalInterface;
import flash.net.URLRequest;

/**
 * What `turu.swf` needs from the player (Ruffle on desktop and Android): registering and calling
 * `ExternalInterface` callbacks, loading a SWF, and putting the game on stage.
 */
public class Host {
    private var stage:Stage;
    /** The game on screen, taken off by reference when another replaces it. */
    private var shown:DisplayObject;

    public function Host(stage:Stage) {
        this.stage = stage;
    }

    /** Lets the bot call `fn` by `name`. */
    public function addCallback(name:String, fn:Function):void {
        ExternalInterface.addCallback(name, fn);
    }

    /** Tells the bot of an event, with `args` as the call's arguments. */
    public function call(name:String, args:Array):void {
        if (ExternalInterface.available) {
            ExternalInterface.call.apply(ExternalInterface, [name].concat(args));
        }
    }

    /** Creates a Loader loading `url`. */
    public function load(url:String):Loader {
        // No LoaderContext: as VibeSkua's, the game gets a domain under this SWF's.
        var loader:Loader = new Loader();
        loader.load(new URLRequest(url));
        return loader;
    }

    /** Puts `game` on screen in place of `main` (the host SWF's root) and any earlier game. */
    public function show(main:DisplayObject, game:DisplayObject):void {
        if (main.parent == stage) {
            stage.removeChild(main);
        }
        if (shown != null && shown != game && shown.parent == stage) {
            stage.removeChild(shown);
        }
        shown = game;
        stage.addChild(game);
        stage.scaleMode = StageScaleMode.SHOW_ALL;
        // Centred: VibeSkua's TOP leaves all the empty space under the game.
        stage.align = "";
    }
}
}
