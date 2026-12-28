# Setting up Clipflow

The first start guides you through everything below. You can skip any step and return to it from the Overview.

## Install

1. Run `Clipflow_1.0.0_x64-setup.exe`. It installs for your Windows account only and needs no administrator rights.
2. Windows may say "Windows protected your PC", because the installer has no paid signing certificate. Choose **More info**, then **Run anyway**. Do this only with an installer from your own build page.
3. To update, run a newer installer over the old one. Your data stays.

## AI provider

Clipflow uses your own key from Anthropic, OpenAI, Google Gemini or any OpenAI-compatible service. Usage is billed by that company, separately from any chat subscription.

- **Anthropic can't turn speech into text.** For captions that follow speech, also connect OpenAI, Gemini or Groq, or install local speech recognition in Settings, Videos.
- You can choose a provider and model per task, and set a monthly limit, in AI Providers.

## YouTube

Integrations, YouTube, **Set up** shows each step with a picture and a link.

1. Create a Google Cloud project and switch on the YouTube Data API v3.
2. Fill in the consent screen, choose External, then **Publish app**. If it stays in testing, Google signs you out every 7 days.
3. Create a client of type **Desktop app** and paste its ID and secret into Clipflow.
4. Sign in. Google warns that the app is unverified, because it is your own private project. Tick every permission box.

Google may keep videos from new, unreviewed projects private. Clipflow checks each upload and says so if that happens. The remedy is Google's own API review, which you request for your project.

## Instagram and Facebook

You need a professional Instagram account linked to a Facebook Page. Personal accounts can't be published to by any app.

1. Integrations, Instagram and Facebook, **Set up**, and follow the steps.
2. **Keep the Meta app in development mode while you sign in.** Meta accepts a sign-in address on your own PC only in that mode.
3. Facebook may show posts from an app in development mode only to people with a role in that app. If your reels are visible only to you, switch the app to Live after signing in. To sign in again later, switch back to development mode first.

This connection was tested against a simulated Meta service, not a live account. Post one test video before you plan a month.

## Moving to another PC

Use Settings, Backups to make a backup, install Clipflow on the new PC and restore it there. API keys and sign-ins are encrypted for one Windows account, so Clipflow lists the ones to connect again.
