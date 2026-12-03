/*
 * The main window's touch presentation under air/OS Mobile (MobileShell),
 * built with Mobile Kit: Android's state with Start/Stop and Show Android,
 * the installed apps as a grid of icons (tap to open, long press for Open /
 * Uninstall), Install App through the file panel, and the settings as
 * grouped tables. A phone stacks the state over the pages and has a tab bar
 * at the bottom; a tablet puts the state beside them. See docs/mobile.md.
 *
 * The view talks to the engine only through its window, with the messages
 * in protocol.h; the window feeds it the engine's news.
 */
#ifndef AIRDROID_MOBILE_H
#define AIRDROID_MOBILE_H

#include <GroupView.h>

#include <string>
#include <vector>

#include "protocol.h"

class BBitmap;
class BFilePanel;
class AppGrid;
class StateView;

namespace BMobileKit {
class MetalBar;
class MetalButton;
class NavigationView;
class SegmentedControl;
class TableView;
class TitleView;
}


struct MobileApp {
	std::string package;
	std::string name;
	BBitmap* icon;		// owned by whoever holds the entry; may be NULL
};


class MobileManager : public BGroupView {
public:
								MobileManager();
	virtual						~MobileManager();

	virtual	void				AttachedToWindow();
	virtual	void				FrameResized(float width, float height);
	virtual	void				MessageReceived(BMessage* message);

	// The engine's news (the window is locked).
			void				SetStatus(const char* text, float progress);
			void				SetPhase(int32 phase);
			// Takes the icons.
			void				SetApps(std::vector<MobileApp>& apps);
			void				SetMultiWindow(bool on);
			void				SetSettings(const AdSettings& settings);

	// The icon size of the app grid, for the icons SetApps() gets.
	static	int32				IconSize();

private:
			enum PageKind {
				kPageApps,
				kPageSettings,
				kPageChoice
			};
			struct Page {
				PageKind kind;
				std::string which;		// the setting of a choice page
				std::string title;
				BMobileKit::TableView* table;
			};

			void				_SetTablet(bool tablet);
			void				_SelectTab(int32 tab);
			void				_UpdateBars();
			void				_UpdateButtons();
			void				_PushChoice(const std::string& which);
			void				_Back();
			void				_FillSettings();
			void				_FillChoice(Page& page);
			void				_Save();
			void				_Send(int32 action);
			BView*				_TablePage(const char* name,
									BMobileKit::TableView** table);

			bool				fTablet;
			bool				fSized;
			int32				fTab;
			int32				fPhase;
			bool				fMultiWindow;
			bool				fHaveSettings;
			AdSettings			fSettings;
			std::vector<Page>	fSettingsStack;
			BFilePanel*			fFolderPanel;

			BMobileKit::MetalBar* fBar;
			BMobileKit::MetalButton* fBack;
			BMobileKit::TitleView* fTitle;
			BMobileKit::SegmentedControl* fTabletTabs;
			BMobileKit::MetalButton* fInstall;
			BGroupView*			fColumns;
			BGroupView*			fStatusBox;
			BGroupView*			fButtons;
			StateView*			fState;
			BMobileKit::MetalButton* fPower;
			BMobileKit::MetalButton* fShow;
			BView*				fPages;
			BView*				fAppsPage;
			AppGrid*			fGrid;
			BMobileKit::NavigationView* fSettingsNav;
			BMobileKit::MetalBar* fBottomBar;
			BMobileKit::SegmentedControl* fPhoneTabs;
};


#endif	// AIRDROID_MOBILE_H
