import GObject from 'gi://GObject?version=2.0';
import Gtk from 'gi://Gtk?version=4.0';
import Pango from 'gi://Pango?version=1.0';

export const POPUP_ANIMATION_MILLISECONDS = 400;
const ICON_SIZE_PIXELS = 16;
const MENU_HEADER_ICON_SIZE_PIXELS = 24;
const QUICK_SETTINGS_COLUMN_COUNT = 2;
const GRID_SPACING_PIXELS = 12;
const TOGGLE_CONTENT_SPACING_PIXELS = 9;
const SLIDER_SPACING_PIXELS = 6;
const MENU_ITEM_SPACING_PIXELS = 12;

function setChecked(widget, checked) {
    if (checked) widget.set_state_flags(Gtk.StateFlags.CHECKED, false);
    else widget.unset_state_flags(Gtk.StateFlags.CHECKED);
}

function ellipsizedLabel(cssClass) {
    return new Gtk.Label({ css_classes: [cssClass], xalign: 0, hexpand: true, max_width_chars: 1, ellipsize: Pango.EllipsizeMode.END });
}

function labelAccessibly(widget, label) {
    widget.update_property([Gtk.AccessibleProperty.LABEL], [label]);
}

export const QuickToggle = GObject.registerClass({
    Properties: {
        'title': GObject.ParamSpec.string('title', null, null, GObject.ParamFlags.READWRITE, ''),
        'subtitle': GObject.ParamSpec.string('subtitle', null, null, GObject.ParamFlags.READWRITE, ''),
        'icon-name': GObject.ParamSpec.override('icon-name', Gtk.Button),
        'checked': GObject.ParamSpec.boolean('checked', null, null, GObject.ParamFlags.READWRITE, false),
    },
}, class QuickToggle extends Gtk.Button {
    constructor({ title = '', subtitle = '', iconName = '', ...params } = {}) {
        super({ css_classes: ['quick-toggle'], ...params });
        this._checked = false;
        const box = new Gtk.Box({ spacing: TOGGLE_CONTENT_SPACING_PIXELS, hexpand: true });
        this._icon = new Gtk.Image({ css_classes: ['quick-toggle-icon'], pixel_size: ICON_SIZE_PIXELS });
        box.append(this._icon);
        const titleBox = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL, valign: Gtk.Align.CENTER, hexpand: true });
        this._title = ellipsizedLabel('quick-toggle-title');
        this._subtitle = ellipsizedLabel('quick-toggle-subtitle');
        this._subtitle.visible = false;
        titleBox.append(this._title);
        titleBox.append(this._subtitle);
        box.append(titleBox);
        this.set_child(box);
        this.title = title;
        this.subtitle = subtitle;
        this.icon_name = iconName;
    }

    get title() {
        return this._title?.label ?? '';
    }

    set title(title) {
        if (!this._title || this._title.label === title) return;
        this._title.label = title;
        this.notify('title');
    }

    get subtitle() {
        return this._subtitle?.label ?? '';
    }

    set subtitle(subtitle) {
        if (!this._subtitle || this._subtitle.label === (subtitle ?? '')) return;
        this._subtitle.label = subtitle ?? '';
        this._subtitle.visible = Boolean(subtitle);
        this.notify('subtitle');
    }

    get icon_name() {
        return this._icon?.icon_name ?? null;
    }

    set icon_name(iconName) {
        if (!this._icon || this._icon.icon_name === iconName) return;
        this._icon.icon_name = iconName;
        this.notify('icon-name');
    }

    get checked() {
        return this._checked ?? false;
    }

    set checked(checked) {
        if (this._checked === checked) return;
        this._checked = checked;
        setChecked(this, checked);
        this.notify('checked');
    }
});

export const PopupMenuItem = GObject.registerClass(class PopupMenuItem extends Gtk.Button {
    constructor(text, iconName = null, subtitle = null) {
        super({ css_classes: ['popup-menu-item'] });
        const box = new Gtk.Box({ spacing: MENU_ITEM_SPACING_PIXELS });
        if (iconName) box.append(new Gtk.Image({ icon_name: iconName, pixel_size: ICON_SIZE_PIXELS }));
        const label = ellipsizedLabel('popup-menu-item-label');
        label.label = text;
        box.append(label);
        if (subtitle) box.append(new Gtk.Label({ label: subtitle, css_classes: ['popup-menu-item-subtitle'] }));
        this._ornament = new Gtk.Image({ icon_name: 'object-select-symbolic', pixel_size: ICON_SIZE_PIXELS, visible: false });
        box.append(this._ornament);
        this.set_child(box);
    }

    setOrnamentChecked(checked) {
        this._ornament.visible = checked;
    }
});

export function popupSeparatorMenuItem() {
    return new Gtk.Separator({ css_classes: ['popup-separator-menu-item'] });
}

export const QuickToggleMenu = GObject.registerClass({
    Signals: {
        'open-state-changed': { param_types: [GObject.TYPE_BOOLEAN] },
    },
}, class QuickToggleMenu extends Gtk.Revealer {
    constructor(closeQuickSettings) {
        super({
            transition_type: Gtk.RevealerTransitionType.SLIDE_DOWN,
            transition_duration: POPUP_ANIMATION_MILLISECONDS / 2,
            visible: false,
        });
        this.isOpen = false;
        this._closeQuickSettings = closeQuickSettings;
        this.box = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL, css_classes: ['quick-toggle-menu'] });
        this._header = new Gtk.Box({ css_classes: ['header'], spacing: GRID_SPACING_PIXELS, visible: false });
        this._headerIcon = new Gtk.Image({ css_classes: ['icon'], pixel_size: MENU_HEADER_ICON_SIZE_PIXELS, valign: Gtk.Align.CENTER });
        this._headerTitle = new Gtk.Label({ css_classes: ['title'], xalign: 0, valign: Gtk.Align.CENTER });
        this._header.append(this._headerIcon);
        this._header.append(this._headerTitle);
        this.box.append(this._header);
        this.set_child(this.box);
        this.connect('notify::child-revealed', () => {
            if (!this.child_revealed && !this.isOpen) this.set_visible(false);
        });
    }

    setHeader(iconName, title) {
        this._headerIcon.icon_name = iconName;
        this._headerTitle.label = title;
        this._header.visible = true;
    }

    syncChecked(checked) {
        if (checked) this._headerIcon.add_css_class('active');
        else this._headerIcon.remove_css_class('active');
    }

    addMenuItem(widget) {
        this.box.append(widget);
    }

    addAction(label, callback, iconName = null) {
        const item = new PopupMenuItem(label, iconName);
        item.connect('clicked', callback);
        this.addMenuItem(item);
        return item;
    }

    addSettingsAction(label, command) {
        return this.addAction(label, () => {
            this._closeQuickSettings();
            command();
        });
    }

    open() {
        if (this.isOpen) return;
        this.isOpen = true;
        this.set_visible(true);
        this.set_reveal_child(true);
        this.emit('open-state-changed', true);
    }

    close() {
        if (!this.isOpen) return;
        this.isOpen = false;
        this.set_reveal_child(false);
        this.emit('open-state-changed', false);
    }
});

export const QuickMenuToggle = GObject.registerClass({
    Properties: {
        'title': GObject.ParamSpec.string('title', null, null, GObject.ParamFlags.READWRITE, ''),
        'subtitle': GObject.ParamSpec.string('subtitle', null, null, GObject.ParamFlags.READWRITE, ''),
        'icon-name': GObject.ParamSpec.string('icon-name', null, null, GObject.ParamFlags.READWRITE, ''),
        'checked': GObject.ParamSpec.boolean('checked', null, null, GObject.ParamFlags.READWRITE, false),
        'menu-enabled': GObject.ParamSpec.boolean('menu-enabled', null, null, GObject.ParamFlags.READWRITE, true),
    },
    Signals: {
        'clicked': {},
    },
}, class QuickMenuToggle extends Gtk.Box {
    constructor({ title = '', subtitle = '', iconName = '', menuButtonAccessibleName = 'Open menu', closeQuickSettings }) {
        super({ css_classes: ['quick-toggle-has-menu'] });
        this._checked = false;
        this._menuEnabled = true;
        this.set_overflow(Gtk.Overflow.HIDDEN);
        this._contents = new QuickToggle({ title, subtitle, iconName, hexpand: true });
        this.append(this._contents);
        this._separator = new Gtk.Box({ css_classes: ['quick-toggle-separator'] });
        this.append(this._separator);
        this._menuButton = new Gtk.Button({ icon_name: 'go-next-symbolic', css_classes: ['quick-toggle-menu-button', 'icon-button'] });
        labelAccessibly(this._menuButton, menuButtonAccessibleName);
        this.append(this._menuButton);
        this.menu = new QuickToggleMenu(closeQuickSettings);
        this._contents.connect('clicked', () => this.emit('clicked'));
        this._menuButton.connect('clicked', () => this.menu.open());
    }

    get title() {
        return this._contents?.title ?? '';
    }

    set title(title) {
        if (!this._contents || this._contents.title === title) return;
        this._contents.title = title;
        this.notify('title');
    }

    get subtitle() {
        return this._contents?.subtitle ?? '';
    }

    set subtitle(subtitle) {
        if (!this._contents || this._contents.subtitle === (subtitle ?? '')) return;
        this._contents.subtitle = subtitle;
        this.notify('subtitle');
    }

    get icon_name() {
        return this._contents?.icon_name ?? '';
    }

    set icon_name(iconName) {
        if (!this._contents || this._contents.icon_name === iconName) return;
        this._contents.icon_name = iconName;
        this.notify('icon-name');
    }

    get checked() {
        return this._checked ?? false;
    }

    set checked(checked) {
        if (this._checked === checked) return;
        this._checked = checked;
        setChecked(this, checked);
        setChecked(this._menuButton, checked);
        this._contents.checked = checked;
        this.menu.syncChecked(checked);
        this.notify('checked');
    }

    get menu_enabled() {
        return this._menuEnabled ?? true;
    }

    set menu_enabled(menuEnabled) {
        if (this._menuEnabled === menuEnabled) return;
        this._menuEnabled = menuEnabled;
        this._menuButton.visible = menuEnabled;
        this._separator.visible = menuEnabled;
        if (menuEnabled) this.remove_css_class('menu-disabled');
        else this.add_css_class('menu-disabled');
        if (!menuEnabled) this.menu.close();
        this.notify('menu-enabled');
    }
});

export const QuickSlider = GObject.registerClass({
    Signals: {
        'icon-clicked': {},
    },
}, class QuickSlider extends Gtk.Box {
    constructor({ iconName, iconReactive = false, iconLabel = '', accessibleName }) {
        super({ css_classes: ['quick-slider'], spacing: SLIDER_SPACING_PIXELS });
        this._icon = new Gtk.Image({ icon_name: iconName, pixel_size: ICON_SIZE_PIXELS });
        this._iconButton = new Gtk.Button({ child: this._icon, css_classes: ['icon-button', 'flat'], can_target: iconReactive, can_focus: iconReactive });
        labelAccessibly(this._iconButton, iconLabel);
        this._iconButton.connect('clicked', () => this.emit('icon-clicked'));
        this.append(this._iconButton);
        this.slider = Gtk.Scale.new_with_range(Gtk.Orientation.HORIZONTAL, 0, 1, 0.01);
        this.slider.set_draw_value(false);
        this.slider.set_hexpand(true);
        labelAccessibly(this.slider, accessibleName);
        const sliderBin = new Gtk.Box({ css_classes: ['slider-bin'], hexpand: true, valign: Gtk.Align.CENTER });
        sliderBin.append(this.slider);
        this.append(sliderBin);
    }

    set iconName(iconName) {
        this._icon.icon_name = iconName;
    }

    set iconLabel(iconLabel) {
        labelAccessibly(this._iconButton, iconLabel);
    }
});

export const QuickSettingsGrid = GObject.registerClass(class QuickSettingsGrid extends Gtk.Grid {
    constructor() {
        super({ css_classes: ['quick-settings-grid'], row_spacing: GRID_SPACING_PIXELS, column_spacing: GRID_SPACING_PIXELS, column_homogeneous: true });
        this._items = [];
    }

    addItem(item, columnSpan = 1) {
        this._items.push({ item, columnSpan: Math.min(columnSpan, QUICK_SETTINGS_COLUMN_COUNT) });
        item.connect('notify::visible', () => this._arrange());
        this._arrange();
    }

    get menus() {
        return this._items.map(({ item }) => item.menu).filter(Boolean);
    }

    _arrange() {
        for (let child = this.get_first_child(); child; child = this.get_first_child()) this.remove(child);
        let row = 0;
        let column = 0;
        let rowItems = [];
        const finishRow = () => {
            if (rowItems.length === 0) return;
            row += 1;
            for (const { menu } of rowItems) {
                if (!menu) continue;
                this.attach(menu, 0, row, QUICK_SETTINGS_COLUMN_COUNT, 1);
                row += 1;
            }
            rowItems = [];
            column = 0;
        };
        for (const { item, columnSpan } of this._items) {
            if (!item.visible) continue;
            if (column + columnSpan > QUICK_SETTINGS_COLUMN_COUNT) finishRow();
            this.attach(item, column, row, columnSpan, 1);
            rowItems.push(item);
            column += columnSpan;
            if (column === QUICK_SETTINGS_COLUMN_COUNT) finishRow();
        }
        finishRow();
    }
});
