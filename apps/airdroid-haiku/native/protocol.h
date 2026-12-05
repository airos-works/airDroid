/*
 * What the main window's two presentations (host.cpp's desktop window and
 * mobile.cpp's touch view) share: the actions they send the engine, the
 * window messages that carry them and the settings with their choices.
 *
 * Keep the AD_ACT_* ids in step with src/host.rs (action).
 */
#ifndef AIRDROID_PROTOCOL_H
#define AIRDROID_PROTOCOL_H

#include <OS.h>
#include <String.h>

#include <algorithm>
#include <string>
#include <utility>
#include <vector>


// AD_ACTION ids (the main window's menu and buttons)
enum {
	AD_ACT_SHOW_FULL_UI = 1,
	AD_ACT_INSTALL_APK = 2,	// opens the file panel; the choice comes as AD_REFS
	AD_ACT_STOP = 3,
	AD_ACT_START = 4,
	AD_ACT_REMOVE_APP = 5,	// text: package
	AD_ACT_SETUP = 6,
	AD_ACT_TOGGLE_MULTIWINDOW = 7,
	AD_ACT_SETTINGS = 8,		// opens the settings window
	AD_ACT_SAVE_SETTINGS = 9,	// text: "key=value" lines
	AD_ACT_NEW_DATA = 10,		// set Android's data aside, start with new
};

// Where Android is (ad_main_set_phase(); engine.rs Phase).
enum {
	AD_PHASE_NOT_INSTALLED = 0,
	AD_PHASE_DOWNLOADING = 1,
	AD_PHASE_STOPPED = 2,
	AD_PHASE_STARTING = 3,
	AD_PHASE_BOOTED = 4,
	AD_PHASE_STOPPING = 5,
};

// Messages to the main window, which passes them on to the engine.
static const uint32 kMsgAction = 'adAc';		// "action": AD_ACT_*
static const uint32 kMsgLaunchApp = 'adLa';		// "package"
static const uint32 kMsgRemoveApp = 'adRm';		// "package"
static const uint32 kMsgSaveSettings = 'adSS';	// "text": key=value lines


// The settings the settings window and the mobile pages edit. gpu: 0 auto,
// 1 virgl, 2 none, 3 venus (as ad_settings_show() gets it).
struct AdSettings {
	uint32 ramMB = 4096;
	uint32 cpus = 2;
	uint32 gpu = 0;
	uint32 dpi = 0;
	bool touch = false;
	bool play = false;
	std::string share;		// empty: no shared folder
};

typedef std::vector<std::pair<BString, uint32> > AdChoices;


// The memory sizes offered: at most three quarters of the machine, and the
// current value.
inline AdChoices
AdMemoryChoices(uint32 current)
{
	system_info info;
	get_system_info(&info);
	uint64 totalMB = info.max_pages * (uint64)B_PAGE_SIZE / (1024 * 1024);
	AdChoices choices;
	const uint32 sizes[] = { 2048, 3072, 4096, 6144, 8192, 12288, 16384 };
	for (uint32 size : sizes) {
		if (size > totalMB * 3 / 4 && size != current)
			continue;
		BString label;
		label << size / 1024 << " GB";
		choices.push_back(std::make_pair(label, size));
	}
	return choices;
}


inline AdChoices
AdProcessorChoices(uint32 current)
{
	system_info info;
	get_system_info(&info);
	AdChoices choices;
	for (uint32 n = 1; n <= std::max(info.cpu_count, current); n++) {
		BString label;
		label << n;
		choices.push_back(std::make_pair(label, n));
	}
	return choices;
}


inline AdChoices
AdGraphicsChoices()
{
	AdChoices choices;
	choices.push_back(std::make_pair(BString("Automatic"), 0u));
	choices.push_back(std::make_pair(BString("The GPU (virgl)"), 1u));
	choices.push_back(std::make_pair(BString("The GPU, Vulkan too (experimental)"), 3u));
	choices.push_back(std::make_pair(BString("Software (SwiftShader)"), 2u));
	return choices;
}


inline AdChoices
AdDensityChoices()
{
	AdChoices choices;
	const uint32 densities[] = { 0, 120, 160, 213, 240, 280, 320 };
	for (uint32 d : densities) {
		BString label;
		if (d == 0)
			label = "Android's default";
		else
			label << d << " dpi";
		choices.push_back(std::make_pair(label, d));
	}
	return choices;
}


// The label of a value among choices (the value itself if it is not one).
inline BString
AdChoiceLabel(const AdChoices& choices, uint32 value)
{
	for (const auto& choice : choices) {
		if (choice.second == value)
			return choice.first;
	}
	BString label;
	label << value;
	return label;
}


// The settings as the engine takes them (AD_ACT_SAVE_SETTINGS).
inline BString
AdSettingsText(const AdSettings& settings)
{
	BString text;
	text << "ram=" << settings.ramMB << "\n"
		<< "cpus=" << settings.cpus << "\n"
		<< "gpu=" << (settings.gpu == 1 ? "virgl" : settings.gpu == 2 ? "none"
			: settings.gpu == 3 ? "venus" : "auto") << "\n"
		<< "dpi=" << settings.dpi << "\n"
		<< "play=" << (settings.play ? 1 : 0) << "\n"
		<< "touch=" << (settings.touch ? 1 : 0) << "\n"
		<< "share=" << settings.share.c_str() << "\n";
	return text;
}

#endif	// AIRDROID_PROTOCOL_H
