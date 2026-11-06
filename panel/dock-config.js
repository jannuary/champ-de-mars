import Gio from 'gi://Gio?version=2.0';
import GioUnix from 'gi://GioUnix?version=2.0';
import GLib from 'gi://GLib?version=2.0';

const settings = new Gio.Settings({ schema_id: 'org.gnome.shell' });
const favorites = settings.get_strv('favorite-apps')
    .filter((desktopId) => GioUnix.DesktopAppInfo.new(desktopId) !== null)
    .map((desktopId) => JSON.stringify(desktopId.replace(/\.desktop$/, '')));
const [, template] = GLib.file_get_contents(ARGV[0]);
const pinnedApplications = favorites.length > 0 ? `pins = ${favorites.join(', ')}` : '';
print(new TextDecoder().decode(template).replace('pins = @FAVORITE_APPLICATIONS@', pinnedApplications));
