# Clipflow privacy policy

Last updated: 29 December 2026

Clipflow is a Windows app for making and publishing short videos to your own accounts. It runs on your PC. There is no Clipflow server, and the app contains no advertising or usage tracking.

## What stays on your PC

- Your videos, captions, brand settings, schedule, business records and activity history.
- The names, IDs and statistics of the accounts you connect.
- Your API keys and account sign-ins, encrypted for your Windows account.

The people who make Clipflow don't receive any of this.

## Google and YouTube data

Clipflow uses the YouTube API Services. When you connect a YouTube channel, it asks for permission to:

- **Manage your YouTube account:** read your channel's name and picture, check the status of videos Clipflow uploaded, set or cancel their release time, and set their thumbnail.
- **Upload videos:** publish the videos you approve, or that you have allowed Clipflow to publish automatically.
- **View YouTube Analytics reports:** show the statistics of your channel and videos inside the app.

This data goes directly between your PC and Google. It is stored only on your PC and in backups you make. It is not sold, not used for advertising, and not shared with anyone else. Statistics from your channel are not sent to AI providers.

Clipflow's use and transfer of information received from Google APIs adheres to the [Google API Services User Data Policy](https://developers.google.com/terms/api-services-user-data-policy), including the Limited Use requirements.

By connecting YouTube you also agree to the [YouTube Terms of Service](https://www.youtube.com/t/terms). Google's handling of your data is described in the [Google Privacy Policy](https://policies.google.com/privacy).

## Other services Clipflow contacts

Clipflow contacts these only for features you set up or use:

- **Meta (Instagram and Facebook):** sends the videos and text you publish and reads the statistics of the accounts you connect.
- **The AI provider you choose:** receives what a task needs, such as the sound of a clip, a few still pictures from it, its transcript, titles from your sources, and your brand's description. You use your own key, so that provider's privacy policy applies. Speech recognition can run on your PC instead.
- **Google Trends:** the public list of rising searches for your country is read to rate finds. Nothing about you or your finds is sent. You can switch it off.
- **AI on your PC (Ollama):** if you use it, no text, sound or picture goes to an AI company. Ollama downloads the models from its own servers.
- **Incompetech:** the list of Kevin MacLeod's free music and the chosen songs are downloaded from incompetech.com. Nothing about you or your videos is sent. You can switch music off for each brand.
- **Instagram's music library:** a mood such as “uplifting”, or the words you search for, is sent to Meta to find a song.
- **Your sources:** the websites, feeds and channels you add are visited to look for new items.
- **GitHub and Hugging Face:** optional tools are downloaded from here if you switch them on.

## Removing access and deleting data

- **Disconnect an account** in Clipflow under Integrations. For YouTube this also asks Google to cancel the access. You can remove it yourself at any time at [Google's connections page](https://myaccount.google.com/connections).
- **Delete videos and brands** inside Clipflow.
- **Delete everything** by removing the folder `%APPDATA%\app.clipflow.desktop`, plus any other folders you chose for videos, backups or exports. Statistics and backups already saved on your PC stay until you do this.

Videos already published stay on YouTube, Instagram or Facebook until you delete them there.

## Questions

Open an issue on the [project page](https://github.com/TejasBansalDEV/CLIPFLOW/issues). Issues are public, so don't include private information.
