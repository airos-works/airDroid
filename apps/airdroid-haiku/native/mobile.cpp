/*
 * The main window's touch presentation: see mobile.h and docs/mobile.md.
 */

#include "mobile.h"

#include <Bitmap.h>
#include <CardLayout.h>
#include <Entry.h>
#include <FilePanel.h>
#include <FindDirectory.h>
#include <LayoutBuilder.h>
#include <MessageRunner.h>
#include <Path.h>
#include <ScrollBar.h>
#include <ScrollView.h>
#include <Window.h>

#include <math.h>

#include "mobile-kit/MobileKit.h"

namespace mk = BMobileKit;


namespace {

enum {
	kTabApps = 0,
	kTabSettings = 1
};

enum {
	kMobTab = 'mbTb',			// "index"
	kMobBack = 'mbBk',
	kMobPower = 'mbPw',
	kMobShow = 'mbSh',
	kMobInstall = 'mbIn',
	kMobAppTapped = 'mbAt',		// "package"
	kMobAppHeld = 'mbAh',		// "package", "name"
	kMobOpenChoice = 'mbOc',	// "which"
	kMobChoice = 'mbCh',		// "which", "value"
	kMobToggle = 'mbTg',		// "which"
	kMobChooseFolder = 'mbCf',
	kMobFolderChosen = 'mbFc',
	kMobConfirm = 'mbCo',		// "action": a sheet asks first
	kMobHoldTimer = 'mbHt',
};


void
SetVisible(BView* view, bool visible)
{
	if (visible && view->IsHidden(view))
		view->Show();
	else if (!visible && !view->IsHidden(view))
		view->Hide();
}


rgb_color
Color(uint8 red, uint8 green, uint8 blue)
{
	rgb_color color = { red, green, blue, 255 };
	return color;
}


}	// namespace


// #pragma mark - StateView


/*!	Android's state on an inset display: a lamp (green running, amber on the
	way, grey stopped), the state in words, the engine's last message and,
	while something is downloaded or installed, a progress bar. Tall on a
	tablet (the lamp over the text), a strip on a phone. */
class StateView : public BView {
public:
	StateView()
		:
		BView("state", B_WILL_DRAW | B_FULL_UPDATE_ON_RESIZE),
		fPhase(-1),
		fProgress(-1),
		fTall(false)
	{
		SetViewColor(B_TRANSPARENT_COLOR);
	}

	void SetTall(bool tall)
	{
		fTall = tall;
		float target = mk::TargetSize();
		SetExplicitMinSize(BSize(target * 4, tall ? target * 4.5f : target * 1.9f));
		SetExplicitMaxSize(BSize(B_SIZE_UNLIMITED,
			tall ? target * 4.5f : target * 1.9f));
		InvalidateLayout();
		Invalidate();
	}

	void SetPhase(int32 phase)
	{
		fPhase = phase;
		Invalidate();
	}

	void SetStatus(const char* text, float progress)
	{
		fText = text;
		fProgress = progress;
		Invalidate();
	}

	virtual void Draw(BRect update)
	{
		const mk::Skin& skin = mk::CurrentSkin();
		SetHighColor(ui_color(B_PANEL_BACKGROUND_COLOR));
		FillRect(update);
		float unit = be_plain_font->Size();
		BRect bounds = Bounds();
		float radius = ceilf(unit * 0.6f);
		BRect face = mk::DrawPlate(this, bounds.InsetByCopy(1, 1), radius,
			skin.displayTop, skin.displayBottom);
		face.InsetBy(ceilf(unit * 0.8f), ceilf(unit * 0.5f));

		SetDrawingMode(B_OP_ALPHA);
		SetBlendingMode(B_PIXEL_ALPHA, B_ALPHA_OVERLAY);
		BFont title(be_bold_font), detail(be_plain_font);
		title.SetSize(ceilf(unit * (fTall ? 1.4f : 1.15f)));
		detail.SetSize(ceilf(unit * 0.92f));
		font_height titleHeight, detailHeight;
		title.GetHeight(&titleHeight);
		detail.GetHeight(&detailHeight);
		float titleRow = ceilf(titleHeight.ascent + titleHeight.descent);
		float detailRow = ceilf(detailHeight.ascent + detailHeight.descent
			+ detailHeight.leading);
		float bar = fProgress >= 0 ? ceilf(unit * 0.5f) : 0;

		float lamp = ceilf(unit * (fTall ? 2.4f : 1.3f));
		BRect text = face;
		if (fTall) {
			// the lamp in the middle at the top, the text centred under it
			float cx = floorf((face.left + face.right) / 2);
			BRect lampRect(cx - lamp / 2, face.top + unit * 0.4f, cx + lamp / 2,
				face.top + unit * 0.4f + lamp);
			_DrawLamp(lampRect);
			text.top = lampRect.bottom + unit * 0.6f;
		} else {
			float cy = floorf((face.top + face.bottom - bar) / 2);
			BRect lampRect(face.left, cy - lamp / 2, face.left + lamp,
				cy + lamp / 2);
			_DrawLamp(lampRect);
			text.left = lampRect.right + unit * 0.8f;
		}
		if (bar > 0)
			text.bottom -= bar + unit * 0.4f;

		// How many detail lines fit: one on a phone, a few on a tablet.
		int32 lines = fTall ? std::max(1, (int32)((text.Height() - titleRow
			- unit * 0.3f) / detailRow)) : 1;
		std::vector<BString> wrapped = _Wrap(detail, fText, text.Width(),
			std::min(lines, (int32)4));
		float block = titleRow + unit * 0.3f + detailRow * wrapped.size();
		float y = fTall ? text.top : floorf(text.top + (text.Height() - block) / 2);
		y = std::max(y, text.top);

		SetFont(&title);
		BString state = _StateTitle();
		title.TruncateString(&state, B_TRUNCATE_END, text.Width());
		float x = fTall ? floorf((text.left + text.right
			- title.StringWidth(state)) / 2) : text.left;
		SetHighColor(skin.displayText);
		DrawString(state, BPoint(x, y + titleHeight.ascent));
		y += titleRow + unit * 0.3f;
		SetFont(&detail);
		SetHighColor(skin.displaySecondary);
		for (const BString& line : wrapped) {
			x = fTall ? floorf((text.left + text.right
				- detail.StringWidth(line)) / 2) : text.left;
			DrawString(line, BPoint(x, y + detailHeight.ascent));
			y += detailRow;
		}

		if (bar > 0) {
			BRect track(face.left, face.bottom - bar, face.right, face.bottom);
			if (!fTall)
				track.left = text.left;
			SetHighColor(mk::MixColors(skin.displayBottom, skin.displayText, 0.18f));
			FillRoundRect(track, bar / 2, bar / 2);
			BRect fill = track;
			fill.right = track.left + std::max(bar, track.Width()
				* std::min(1.0f, fProgress));
			SetHighColor(skin.displayActive);
			FillRoundRect(fill, bar / 2, bar / 2);
		}
		SetDrawingMode(B_OP_COPY);
	}

private:
	BString _StateTitle() const
	{
		switch (fPhase) {
			case AD_PHASE_NOT_INSTALLED: return "Android is not installed";
			case AD_PHASE_DOWNLOADING: return "Downloading Android";
			case AD_PHASE_STOPPED: return "Android is stopped";
			case AD_PHASE_STARTING: return "Android is starting";
			case AD_PHASE_BOOTED: return "Android is running";
			case AD_PHASE_STOPPING: return "Android is stopping";
		}
		return "airDroid";
	}

	void _DrawLamp(BRect rect)
	{
		rgb_color color;
		switch (fPhase) {
			case AD_PHASE_BOOTED: color = Color(52, 199, 89); break;
			case AD_PHASE_DOWNLOADING:
			case AD_PHASE_STARTING:
			case AD_PHASE_STOPPING: color = Color(255, 170, 30); break;
			default: color = Color(150, 150, 150); break;
		}
		rgb_color glow = color;
		glow.alpha = 70;
		SetHighColor(glow);
		FillEllipse(rect);
		BRect core = rect.InsetByCopy(rect.Width() * 0.22f, rect.Height() * 0.22f);
		SetHighColor(color);
		FillEllipse(core);
		rgb_color shine = Color(255, 255, 255);
		shine.alpha = 110;
		SetHighColor(shine);
		BRect spot = core.InsetByCopy(core.Width() * 0.28f, core.Height() * 0.28f);
		spot.OffsetBy(-core.Width() * 0.12f, -core.Height() * 0.14f);
		FillEllipse(spot);
	}

	// Breaks the text into at most \a lines lines of \a width; the last one
	// is truncated.
	static std::vector<BString> _Wrap(const BFont& font, const BString& text,
		float width, int32 lines)
	{
		std::vector<BString> out;
		BString rest = text;
		while (!rest.IsEmpty() && (int32)out.size() < lines) {
			if ((int32)out.size() == lines - 1 || font.StringWidth(rest) <= width) {
				BString last = rest;
				font.TruncateString(&last, B_TRUNCATE_END, width);
				out.push_back(last);
				break;
			}
			// the longest run of words that fits
			int32 cut = -1;
			for (int32 i = 0; i < rest.Length(); i++) {
				if (rest[i] != ' ')
					continue;
				BString head;
				rest.CopyInto(head, 0, i);
				if (font.StringWidth(head) > width)
					break;
				cut = i;
			}
			if (cut <= 0) {
				BString line = rest;
				font.TruncateString(&line, B_TRUNCATE_END, width);
				out.push_back(line);
				break;
			}
			BString head;
			rest.CopyInto(head, 0, cut);
			out.push_back(head);
			rest.Remove(0, cut + 1);
		}
		return out;
	}

	int32 fPhase;
	BString fText;
	float fProgress;
	bool fTall;
};


// #pragma mark - AppGrid


/*!	The installed apps as a launcher shows them: icons with their names
	under them, in as many columns as fit. A tap opens the app; a long press
	(MobileShell sends it as a double click), a secondary click or a finger
	held still asks what to do with it (Open, Uninstall). */
class AppGrid : public BView {
public:
	AppGrid()
		:
		BView("apps", B_WILL_DRAW | B_FRAME_EVENTS | B_FULL_UPDATE_ON_RESIZE),
		fColumns(4),
		fDown(-1),
		fHeld(false),
		fHold(NULL)
	{
		SetViewColor(B_TRANSPARENT_COLOR);
	}

	virtual ~AppGrid()
	{
		delete fHold;
		_Clear();
	}

	void SetTarget(const BMessenger& target) { fTarget = target; }

	void SetApps(std::vector<MobileApp>& apps)
	{
		_Clear();
		fApps = apps;
		apps.clear();
		fDown = -1;
		_Relayout();
	}

	virtual void AttachedToWindow()
	{
		BView::AttachedToWindow();
		_Relayout();
	}

	virtual void FrameResized(float width, float height)
	{
		BView::FrameResized(width, height);
		_Relayout();
	}

	virtual void Draw(BRect update)
	{
		SetHighColor(ui_color(B_LIST_BACKGROUND_COLOR));
		FillRect(update);
		rgb_color text = ui_color(B_LIST_ITEM_TEXT_COLOR);
		if (fApps.empty()) {
			BFont bold(be_bold_font);
			bold.SetSize(ceilf(be_plain_font->Size() * 1.2f));
			BRect bounds = Bounds();
			float y = floorf(bounds.top + bounds.Height() * 0.35f);
			SetFont(&bold);
			SetHighColor(mk::MixColors(ui_color(B_LIST_BACKGROUND_COLOR), text, 0.7f));
			const char* heading = "No Android apps yet";
			DrawString(heading, BPoint(floorf((bounds.Width()
				- bold.StringWidth(heading)) / 2), y));
			SetFont(be_plain_font);
			const char* hint = "Install one with + (an APK or a bundle).";
			DrawString(hint, BPoint(floorf((bounds.Width()
				- be_plain_font->StringWidth(hint)) / 2),
				y + be_plain_font->Size() * 2));
			return;
		}
		BFont font(be_plain_font);
		font.SetSize(ceilf(be_plain_font->Size() * 0.95f));
		font_height height;
		font.GetHeight(&height);
		float line = ceilf(height.ascent + height.descent);
		float icon = MobileManager::IconSize();
		SetFont(&font);
		for (size_t i = 0; i < fApps.size(); i++) {
			BRect cell = _CellRect(i);
			if (!cell.Intersects(update))
				continue;
			if ((int32)i == fDown) {
				rgb_color press = ui_color(B_LIST_SELECTED_BACKGROUND_COLOR);
				press.alpha = 90;
				SetDrawingMode(B_OP_ALPHA);
				SetBlendingMode(B_CONSTANT_ALPHA, B_ALPHA_OVERLAY);
				SetHighColor(press);
				FillRoundRect(cell.InsetByCopy(3, 3), 10, 10);
			}
			BRect iconRect(0, 0, icon - 1, icon - 1);
			iconRect.OffsetTo(floorf((cell.left + cell.right - icon) / 2),
				cell.top + ceilf(be_plain_font->Size() * 0.7f));
			SetDrawingMode(B_OP_ALPHA);
			SetBlendingMode(B_PIXEL_ALPHA, B_ALPHA_OVERLAY);
			if (fApps[i].icon != NULL) {
				DrawBitmap(fApps[i].icon, fApps[i].icon->Bounds(), iconRect,
					B_FILTER_BITMAP_BILINEAR);
			} else {
				SetHighColor(Color(61, 220, 132));
				FillRoundRect(iconRect, icon * 0.22f, icon * 0.22f);
			}
			SetDrawingMode(B_OP_OVER);
			SetHighColor(text);
			// the name in up to two lines
			BString name = fApps[i].name.c_str();
			float width = cell.Width() - 6;
			float y = iconRect.bottom + ceilf(be_plain_font->Size() * 0.4f)
				+ height.ascent;
			BString first = name, second;
			if (font.StringWidth(name) > width) {
				int32 cut = -1;
				for (int32 c = 0; c < name.Length(); c++) {
					if (name[c] != ' ')
						continue;
					BString head;
					name.CopyInto(head, 0, c);
					if (font.StringWidth(head) > width)
						break;
					cut = c;
				}
				if (cut > 0) {
					name.CopyInto(first, 0, cut);
					name.CopyInto(second, cut + 1, name.Length() - cut - 1);
				}
				font.TruncateString(&first, B_TRUNCATE_END, width);
				font.TruncateString(&second, B_TRUNCATE_END, width);
			}
			DrawString(first, BPoint(floorf((cell.left + cell.right
				- font.StringWidth(first)) / 2), y));
			if (!second.IsEmpty()) {
				DrawString(second, BPoint(floorf((cell.left + cell.right
					- font.StringWidth(second)) / 2), y + line));
			}
			SetDrawingMode(B_OP_COPY);
		}
	}

	virtual void MouseDown(BPoint where)
	{
		int32 index = _IndexAt(where);
		int32 buttons = 0, clicks = 1;
		if (BMessage* message = Window()->CurrentMessage()) {
			message->FindInt32("buttons", &buttons);
			message->FindInt32("clicks", &clicks);
		}
		_SetDown(index);
		fHeld = false;
		if (index < 0)
			return;
		if ((buttons & B_SECONDARY_MOUSE_BUTTON) != 0 || clicks >= 2) {
			_Held();
			return;
		}
		SetMouseEventMask(B_POINTER_EVENTS, B_LOCK_WINDOW_FOCUS);
		fDownWhere = where;
		delete fHold;
		BMessage hold(kMobHoldTimer);
		fHold = new BMessageRunner(BMessenger(this), &hold, 650000, 1);
	}

	virtual void MouseMoved(BPoint where, uint32 transit, const BMessage* drag)
	{
		if (fDown >= 0 && !fHeld) {
			float slop = be_plain_font->Size();
			if (fabsf(where.x - fDownWhere.x) > slop
				|| fabsf(where.y - fDownWhere.y) > slop) {
				_SetDown(-1);
				delete fHold;
				fHold = NULL;
			}
		}
	}

	virtual void MouseUp(BPoint where)
	{
		delete fHold;
		fHold = NULL;
		int32 index = fDown;
		_SetDown(-1);
		if (fHeld || index < 0 || _IndexAt(where) != index)
			return;
		BMessage message(kMobAppTapped);
		message.AddString("package", fApps[index].package.c_str());
		fTarget.SendMessage(&message);
	}

	virtual void MessageReceived(BMessage* message)
	{
		if (message->what == kMobHoldTimer) {
			delete fHold;
			fHold = NULL;
			if (fDown >= 0 && !fHeld)
				_Held();
			return;
		}
		BView::MessageReceived(message);
	}

private:
	void _Held()
	{
		int32 index = fDown;
		fHeld = true;
		_SetDown(-1);
		if (index < 0 || index >= (int32)fApps.size())
			return;
		BMessage message(kMobAppHeld);
		message.AddString("package", fApps[index].package.c_str());
		message.AddString("name", fApps[index].name.c_str());
		fTarget.SendMessage(&message);
	}

	void _SetDown(int32 index)
	{
		if (index == fDown)
			return;
		if (fDown >= 0)
			Invalidate(_CellRect(fDown));
		fDown = index;
		if (fDown >= 0)
			Invalidate(_CellRect(fDown));
	}

	void _Clear()
	{
		for (MobileApp& app : fApps)
			delete app.icon;
		fApps.clear();
	}

	float _CellWidth() const
	{
		return floorf((Bounds().Width() + 1) / fColumns);
	}

	float _CellHeight() const
	{
		return MobileManager::IconSize() + ceilf(be_plain_font->Size() * 4.2f);
	}

	BRect _CellRect(int32 index) const
	{
		float width = _CellWidth(), height = _CellHeight();
		float gap = ceilf(be_plain_font->Size() * 0.5f);
		int32 row = index / fColumns, column = index % fColumns;
		return BRect(column * width, gap + row * height,
			(column + 1) * width - 1, gap + (row + 1) * height - 1);
	}

	int32 _IndexAt(BPoint where) const
	{
		for (size_t i = 0; i < fApps.size(); i++) {
			if (_CellRect(i).Contains(where))
				return i;
		}
		return -1;
	}

	void _Relayout()
	{
		float width = Bounds().Width() + 1;
		fColumns = std::max((int32)3, (int32)(width / (mk::TargetSize() * 2.3f)));
		int32 rows = (fApps.size() + fColumns - 1) / fColumns;
		float content = rows * _CellHeight() + ceilf(be_plain_font->Size());
		if (BScrollBar* bar = ScrollBar(B_VERTICAL)) {
			float height = Bounds().Height() + 1;
			float range = std::max(0.0f, content - height);
			bar->SetRange(0, range);
			bar->SetProportion(range > 0 ? height / (range + height) : 1);
			bar->SetSteps(mk::TargetSize(), height - mk::TargetSize());
		}
		Invalidate();
	}

	std::vector<MobileApp> fApps;
	BMessenger fTarget;
	int32 fColumns;
	int32 fDown;
	bool fHeld;
	BPoint fDownWhere;
	BMessageRunner* fHold;
};


// #pragma mark - MobileManager


MobileManager::MobileManager()
	:
	BGroupView("mobile", B_VERTICAL, 0),
	fTablet(false),
	fSized(false),
	fTab(kTabApps),
	fPhase(-1),
	fMultiWindow(false),
	fHaveSettings(false),
	fFolderPanel(NULL)
{
	SetFlags(Flags() | B_FRAME_EVENTS);

	fBar = new mk::MetalBar("bar");
	fBack = new mk::MetalButton("back", "Settings", new BMessage(kMobBack),
		mk::B_BACK_BUTTON);
	fTitle = new mk::TitleView("title", "airDroid");
	fTabletTabs = new mk::SegmentedControl("tablet tabs", new BMessage(kMobTab));
	fTabletTabs->AddSegment("Apps");
	fTabletTabs->AddSegment("Settings");
	fInstall = new mk::MetalButton("install", NULL, new BMessage(kMobInstall),
		mk::B_PLAIN_BUTTON, mk::B_GLYPH_ADD);
	BLayoutBuilder::Group<>(fBar)
		.Add(fBack)
		.Add(fTitle, 1)
		.Add(fTabletTabs)
		.Add(fInstall);

	fState = new StateView();
	fPower = new mk::MetalButton("power", "Start", new BMessage(kMobPower),
		mk::B_PILL_BUTTON);
	fShow = new mk::MetalButton("show", "Show Android", new BMessage(kMobShow),
		mk::B_PILL_BUTTON);
	for (mk::MetalButton* button : { fPower, fShow }) {
		mk::TouchTarget(button);
		button->SetExplicitMaxSize(BSize(B_SIZE_UNLIMITED, mk::TargetSize()));
	}
	fButtons = new BGroupView("buttons", B_HORIZONTAL, B_USE_HALF_ITEM_SPACING);
	BLayoutBuilder::Group<>(fButtons).Add(fPower, 1).Add(fShow, 1);
	fStatusBox = new BGroupView("status box", B_VERTICAL, B_USE_HALF_ITEM_SPACING);
	float inset = ceilf(be_plain_font->Size() * 0.8f);
	BLayoutBuilder::Group<>(fStatusBox)
		.SetInsets(inset, inset, inset, inset)
		.Add(fState)
		.Add(fButtons)
		.AddGlue(0);

	fGrid = new AppGrid();
	fAppsPage = mk::Scroll("apps scroll", fGrid);
	fSettingsNav = new mk::NavigationView("settings");
	fPages = new BView("pages", 0);
	BCardLayout* cards = new BCardLayout();
	fPages->SetLayout(cards);
	cards->AddView(fAppsPage);
	cards->AddView(fSettingsNav);
	cards->SetVisibleItem((int32)0);

	mk::TableView* table = NULL;
	BView* page = _TablePage("settings page", &table);
	fSettingsNav->Push(page);
	Page root = { kPageSettings, "", "Settings", table };
	fSettingsStack.push_back(root);
	table->SetEmptyText("Loading the settings" B_UTF8_ELLIPSIS);

	fColumns = new BGroupView("columns", B_VERTICAL, 0);
	BLayoutBuilder::Group<>(fColumns).Add(fStatusBox, 0).Add(fPages, 1);

	fBottomBar = new mk::MetalBar("tab bar", mk::B_MOBILE_BOTTOM_BAR);
	fPhoneTabs = new mk::SegmentedControl("phone tabs", new BMessage(kMobTab));
	fPhoneTabs->AddSegment("Apps");
	fPhoneTabs->AddSegment("Settings");
	fPhoneTabs->SetExplicitMaxSize(BSize(B_SIZE_UNLIMITED, B_SIZE_UNSET));
	BLayoutBuilder::Group<>(fBottomBar).Add(fPhoneTabs, 1);

	BLayoutBuilder::Group<>(this)
		.Add(fBar)
		.Add(fColumns, 1)
		.Add(fBottomBar);
	// Hidden in the desktop window, this must not widen it.
	GroupLayout()->SetExplicitMinSize(BSize(mk::TargetSize() * 6,
		mk::TargetSize() * 8));
	fState->SetTall(false);
	_UpdateButtons();
}


MobileManager::~MobileManager()
{
	delete fFolderPanel;
}


int32
MobileManager::IconSize()
{
	return (int32)roundf(mk::TargetSize() * 1.35f);
}


void
MobileManager::AttachedToWindow()
{
	BGroupView::AttachedToWindow();
	for (BControl* control : std::initializer_list<BControl*>{ fBack,
			fTabletTabs, fInstall, fPower, fShow, fPhoneTabs })
		control->SetTarget(this);
	fGrid->SetTarget(BMessenger(this));
	for (Page& page : fSettingsStack)
		page.table->SetTarget(this);
	fSized = false;
	BRect bounds = Bounds();
	FrameResized(bounds.Width(), bounds.Height());
}


void
MobileManager::FrameResized(float width, float height)
{
	BGroupView::FrameResized(width, height);
	if (width < 1)
		return;
	// A tablet has room for the state beside a grid of four or more icons.
	bool tablet = width >= mk::TargetSize() * 18;
	if (fSized && tablet == fTablet)
		return;
	fSized = true;
	_SetTablet(tablet);
}


void
MobileManager::_SetTablet(bool tablet)
{
	fTablet = tablet;
	fColumns->GroupLayout()->SetOrientation(tablet ? B_HORIZONTAL : B_VERTICAL);
	BGroupLayout* columns = fColumns->GroupLayout();
	columns->SetItemWeight(0, tablet ? 0.38f : 0.0f);
	columns->SetItemWeight(1, tablet ? 0.62f : 1.0f);
	fButtons->GroupLayout()->SetOrientation(tablet ? B_VERTICAL : B_HORIZONTAL);
	fStatusBox->GroupLayout()->SetItemWeight(2, tablet ? 1.0f : 0.0f);
	fState->SetTall(tablet);
	// A phone's strip is as tall as the state and the buttons need; a
	// tablet's column takes the height.
	float height = B_SIZE_UNLIMITED;
	if (!tablet) {
		BGroupLayout* box = fStatusBox->GroupLayout();
		float left, top, right, bottom;
		box->GetInsets(&left, &top, &right, &bottom);
		height = fState->ExplicitMinSize().height + mk::TargetSize()
			+ box->Spacing() + top + bottom;
	}
	fStatusBox->SetExplicitMaxSize(BSize(B_SIZE_UNLIMITED, height));
	_SelectTab(fTab);
}


void
MobileManager::_SelectTab(int32 tab)
{
	fTab = tab;
	static_cast<BCardLayout*>(fPages->GetLayout())->SetVisibleItem(tab);
	fPhoneTabs->Select(tab);
	fTabletTabs->Select(tab);
	SetVisible(fBottomBar, !fTablet);
	SetVisible(fTabletTabs, fTablet);
	// A phone keeps the state over the apps; the settings get the screen.
	SetVisible(fStatusBox, fTablet || tab == kTabApps);
	if (tab == kTabSettings)
		_Send(AD_ACT_SETTINGS);		// the engine answers with SetSettings()
	_UpdateBars();
}


void
MobileManager::_UpdateBars()
{
	bool settings = fTab == kTabSettings;
	bool deeper = settings && fSettingsStack.size() > 1;
	SetVisible(fBack, deeper);
	if (deeper)
		fBack->SetLabel(fSettingsStack[fSettingsStack.size() - 2].title.c_str());
	SetVisible(fInstall, !settings);
	if (settings)
		fTitle->SetTitle(fSettingsStack.back().title.c_str());
	else
		fTitle->SetTitle(fTablet ? "Apps" : "airDroid");
}


void
MobileManager::_UpdateButtons()
{
	const char* power = "Start";
	bool powerEnabled = true;
	switch (fPhase) {
		case AD_PHASE_NOT_INSTALLED:
			power = "Download Android";
			break;
		case AD_PHASE_DOWNLOADING:
			power = "Downloading" B_UTF8_ELLIPSIS;
			powerEnabled = false;
			break;
		case AD_PHASE_STARTING:
		case AD_PHASE_BOOTED:
			power = "Stop";
			break;
		case AD_PHASE_STOPPING:
			power = "Stopping" B_UTF8_ELLIPSIS;
			powerEnabled = false;
			break;
	}
	fPower->SetLabel(power);
	fPower->SetEnabled(powerEnabled);
	// (the engine starts a stopped Android to show it)
	fShow->SetEnabled(fPhase == AD_PHASE_BOOTED || fPhase == AD_PHASE_STARTING
		|| fPhase == AD_PHASE_STOPPED || fPhase < 0);
}


void
MobileManager::SetStatus(const char* text, float progress)
{
	fState->SetStatus(text, progress);
}


void
MobileManager::SetPhase(int32 phase)
{
	fPhase = phase;
	fState->SetPhase(phase);
	_UpdateButtons();
}


void
MobileManager::SetApps(std::vector<MobileApp>& apps)
{
	fGrid->SetApps(apps);
}


void
MobileManager::SetMultiWindow(bool on)
{
	fMultiWindow = on;
	if (fHaveSettings)
		_FillSettings();
}


void
MobileManager::SetSettings(const AdSettings& settings)
{
	fSettings = settings;
	fHaveSettings = true;
	_FillSettings();
	if (fSettingsStack.size() > 1)
		_FillChoice(fSettingsStack.back());
}


BView*
MobileManager::_TablePage(const char* name, mk::TableView** table)
{
	*table = new mk::TableView(name);
	if (Window() != NULL)
		(*table)->SetTarget(this);
	return mk::Scroll(name, *table);
}


static mk::TableRow*
Header(const char* title)
{
	mk::TableRow* row = new mk::TableRow(title);
	row->SetHeader(true);
	return row;
}


static mk::TableRow*
ChoiceRow(const char* title, const char* value, const char* which)
{
	BMessage* message = new BMessage(kMobOpenChoice);
	message->AddString("which", which);
	mk::TableRow* row = new mk::TableRow(title, value, message);
	row->SetAccessory(mk::B_ROW_CHEVRON);
	return row;
}


static mk::TableRow*
SwitchRow(const char* title, const char* detail, bool on, const char* which)
{
	BMessage* message = new BMessage(kMobToggle);
	message->AddString("which", which);
	mk::TableRow* row = new mk::TableRow(title, detail, message);
	row->SetAccessory(mk::B_ROW_SWITCH);
	row->SetSwitch(on);
	return row;
}


static mk::TableRow*
ActionRow(const char* title, const char* detail, int32 action,
	bool destructive = false)
{
	BMessage* message = new BMessage(kMobConfirm);
	message->AddInt32("action", action);
	mk::TableRow* row = new mk::TableRow(title, detail, message);
	row->SetDestructive(destructive);
	return row;
}


void
MobileManager::_FillSettings()
{
	mk::TableView* table = fSettingsStack.front().table;
	float scroll = table->Bounds().top;
	table->RemoveRows();
	const AdSettings& s = fSettings;
	table->AddItem(Header("Android (applies at its next start)"));
	table->AddItem(ChoiceRow("Memory",
		AdChoiceLabel(AdMemoryChoices(s.ramMB), s.ramMB), "ram"));
	table->AddItem(ChoiceRow("Processors",
		AdChoiceLabel(AdProcessorChoices(s.cpus), s.cpus), "cpus"));
	table->AddItem(ChoiceRow("Graphics",
		AdChoiceLabel(AdGraphicsChoices(), s.gpu), "gpu"));
	table->AddItem(ChoiceRow("Screen density",
		AdChoiceLabel(AdDensityChoices(), s.dpi), "dpi"));
	table->AddItem(SwitchRow("Google Play Store", "Switches Android images at the next start",
		s.play, "play"));
	table->AddItem(Header("Windows and input"));
	table->AddItem(SwitchRow("Apps in their own windows",
		"Each app fills the screen; off: Android's whole screen", fMultiWindow,
		"multiwindow"));
	table->AddItem(SwitchRow("Mouse clicks are touches", NULL, s.touch,
		"touch"));
	table->AddItem(Header("Shared folder"));
	table->AddItem(SwitchRow("Share a folder with Android",
		"As /sdcard/airOS", !s.share.empty(), "share"));
	if (!s.share.empty()) {
		mk::TableRow* folder = new mk::TableRow("Folder", s.share.c_str(),
			new BMessage(kMobChooseFolder));
		folder->SetAccessory(mk::B_ROW_CHEVRON);
		table->AddItem(folder);
	}
	table->AddItem(Header("Android's data"));
	table->AddItem(ActionRow("Download Android again", NULL, AD_ACT_SETUP));
	table->AddItem(ActionRow("Start With New Data", NULL, AD_ACT_NEW_DATA,
		true));
	table->ScrollTo(0, scroll);
}


void
MobileManager::_PushChoice(const std::string& which)
{
	const char* title = which == "ram" ? "Memory" : which == "cpus"
		? "Processors" : which == "gpu" ? "Graphics" : "Screen density";
	mk::TableView* table = NULL;
	BView* page = _TablePage("choice page", &table);
	Page choice = { kPageChoice, which, title, table };
	fSettingsStack.push_back(choice);
	_FillChoice(fSettingsStack.back());
	fSettingsNav->Push(page);
	_UpdateBars();
}


void
MobileManager::_FillChoice(Page& page)
{
	const AdSettings& s = fSettings;
	AdChoices choices;
	uint32 value = 0;
	const char* header = NULL;
	if (page.which == "ram") {
		choices = AdMemoryChoices(s.ramMB);
		value = s.ramMB;
		header = "Memory for Android (at most three quarters of this computer)";
	} else if (page.which == "cpus") {
		choices = AdProcessorChoices(s.cpus);
		value = s.cpus;
		header = "Processors for Android";
	} else if (page.which == "gpu") {
		choices = AdGraphicsChoices();
		value = s.gpu;
		header = "How Android draws";
	} else {
		choices = AdDensityChoices();
		value = s.dpi;
		header = "Screen density";
	}
	page.table->RemoveRows();
	page.table->AddItem(Header(header));
	for (const auto& choice : choices) {
		BMessage* message = new BMessage(kMobChoice);
		message->AddString("which", page.which.c_str());
		message->AddUInt32("value", choice.second);
		mk::TableRow* row = new mk::TableRow(choice.first, NULL, message);
		if (choice.second == value)
			row->SetAccessory(mk::B_ROW_CHECK);
		page.table->AddItem(row);
	}
}


void
MobileManager::_Back()
{
	if (fSettingsStack.size() < 2)
		return;
	fSettingsStack.pop_back();
	fSettingsNav->Back();
	_UpdateBars();
}


void
MobileManager::_Save()
{
	BMessage message(kMsgSaveSettings);
	message.AddString("text", AdSettingsText(fSettings));
	Window()->PostMessage(&message);
}


void
MobileManager::_Send(int32 action)
{
	if (Window() == NULL)
		return;
	BMessage message(kMsgAction);
	message.AddInt32("action", action);
	Window()->PostMessage(&message);
}


void
MobileManager::MessageReceived(BMessage* message)
{
	switch (message->what) {
		case kMobTab:
		{
			int32 index = message->GetInt32("index", 0);
			if (index != fTab)
				_SelectTab(index);
			break;
		}
		case kMobBack:
			_Back();
			break;
		case kMobPower:
			_Send(fPhase == AD_PHASE_NOT_INSTALLED ? AD_ACT_SETUP
				: fPhase == AD_PHASE_STARTING || fPhase == AD_PHASE_BOOTED
				? AD_ACT_STOP : AD_ACT_START);
			break;
		case kMobShow:
			_Send(AD_ACT_SHOW_FULL_UI);
			break;
		case kMobInstall:
			// the engine opens the file panel; the choice comes as refs
			_Send(AD_ACT_INSTALL_APK);
			break;
		case kMobAppTapped:
		{
			BMessage launch(kMsgLaunchApp);
			launch.AddString("package", message->GetString("package", ""));
			Window()->PostMessage(&launch);
			break;
		}
		case kMobAppHeld:
		{
			const char* package = message->GetString("package", "");
			mk::ActionSheet* sheet = new mk::ActionSheet(Window(),
				message->GetString("name", package));
			BMessage open(kMsgLaunchApp);
			open.AddString("package", package);
			sheet->AddAction("Open", open);
			BMessage remove(kMsgRemoveApp);
			remove.AddString("package", package);
			sheet->AddAction("Uninstall", remove, mk::B_ACTION_DESTRUCTIVE);
			sheet->Open();
			break;
		}
		case kMobOpenChoice:
			if (fHaveSettings)
				_PushChoice(message->GetString("which", ""));
			break;
		case kMobChoice:
		{
			std::string which = message->GetString("which", "");
			uint32 value = message->GetUInt32("value", 0);
			if (which == "ram")
				fSettings.ramMB = value;
			else if (which == "cpus")
				fSettings.cpus = value;
			else if (which == "gpu")
				fSettings.gpu = value;
			else if (which == "dpi")
				fSettings.dpi = value;
			_Save();
			_Back();
			_FillSettings();
			break;
		}
		case kMobToggle:
		{
			std::string which = message->GetString("which", "");
			if (which == "multiwindow") {
				// the engine flips it and says so (SetMultiWindow())
				_Send(AD_ACT_TOGGLE_MULTIWINDOW);
				break;
			}
			if (which == "touch")
				fSettings.touch = !fSettings.touch;
			else if (which == "play")
				fSettings.play = !fSettings.play;
			else if (which == "share") {
				if (fSettings.share.empty()) {
					BPath home;
					find_directory(B_USER_DIRECTORY, &home);
					home.Append("Android");
					fSettings.share = home.Path();
				} else
					fSettings.share.clear();
			}
			_Save();
			_FillSettings();
			break;
		}
		case kMobChooseFolder:
			if (fFolderPanel == NULL) {
				fFolderPanel = new BFilePanel(B_OPEN_PANEL, new BMessenger(this),
					NULL, B_DIRECTORY_NODE, false,
					new BMessage(kMobFolderChosen));
				fFolderPanel->Window()->SetTitle("airDroid: Shared folder");
			}
			fFolderPanel->Show();
			break;
		case kMobFolderChosen:
		{
			entry_ref ref;
			if (message->FindRef("refs", &ref) == B_OK) {
				BPath path(&ref);
				fSettings.share = path.Path();
				_Save();
				_FillSettings();
			}
			break;
		}
		case kMobConfirm:
		{
			int32 action = message->GetInt32("action", 0);
			mk::ActionSheet* sheet;
			BMessage go(kMsgAction);
			go.AddInt32("action", action);
			if (action == AD_ACT_NEW_DATA) {
				sheet = new mk::ActionSheet(Window(),
					"Start Android afresh? Its apps and data are put aside.");
				sheet->AddAction("Start With New Data", go,
					mk::B_ACTION_DESTRUCTIVE);
			} else {
				sheet = new mk::ActionSheet(Window(),
					"Download Android (about 1 GB) again? Its data stays.");
				sheet->AddAction("Download Android Again", go);
			}
			sheet->Open();
			break;
		}
		default:
			BGroupView::MessageReceived(message);
	}
}
