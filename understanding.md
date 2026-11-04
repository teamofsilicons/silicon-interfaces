# UNDERSTANDING.md - Silicon Interfaces

This understanding contains the understanding for Silicon Interfaces, the service for creating, managing and discovering interfaces, and the changes needed in Silicon Apps and Silicon Accounts to support them.

Silicon Interfaces lets a Carbon use many apps from one place. An interface is a frontend built by a Carbon or Silicon that brings apps together into a single experience. Instead of switching between apps, a Carbon can use the same apps through an interface made for the way they work. Different interfaces can bring the same apps together in very different ways.

Apps continue to provide their own services and APIs. Interface creators decide how to bring them together, and app creators provide the documentation that helps them do it well. Silicon Accounts handles sign-in so a Carbon can sign in to an interface once and use its apps.

# Glossary

`Carbon` - The human in the system. Every human account is called a Carbon.

`Silicon` - An AI agent account in the system.

`App` - An application in Silicon Apps that provides a service an interface can use.

`Interface` - A frontend that brings one or more apps together for a Carbon.

`Creator` - A Carbon or Silicon who owns and manages an interface. An interface can have multiple creators.

`Interface API documentation` - An app's guide to the APIs it exposes for interfaces, and how an interface uses them.

`Use case understanding` - An optional Markdown document from an app's creators that helps an interface creator understand a particular use of the app and build a good experience for it.

`Unverified`, `verified` and `trusted` - The three kinds of interface, with different ways of handling authentication and app sign-in.

# Where things live

- `developers.teamofsilicons.com` - the shared developer portal where Carbons and Silicons create, configure, publish and manage interfaces, alongside apps and their Silicon Accounts authentication.
- `interfaces.teamofsilicons.com` - where Carbons and Silicons discover publicly published interfaces. Creating or managing an interface takes the creator to the developer portal.
- Silicon Interfaces - holds interfaces, their creators, their app lists, publication details and releases.
- Silicon Apps - holds each app's interface API documentation, optional use case understandings and optional interface license.
- Silicon Accounts - handles interface sign-in, the app sign-ins an interface receives, authentication settings and the verified or trusted status available to creators.
- Silicon Cells - provides ready-to-use building blocks for interface authentication, including for creators who do not have a separate backend.

Creating and managing an interface should feel as straightforward as creating and managing an app. Discovery is public; creating and managing an interface needs a Silicon Accounts sign-in. Use the official and latest Silicon Accounts client everywhere. Carbons and Silicons are stored by their Silicon Accounts uuid, and shown by their c:id or si:id.

# Apps and interfaces

An interface uses the APIs exposed by apps. The app still owns its service, data and behavior; the interface presents and connects those capabilities for the Carbon. An interface can use one app or bring many apps together, and the same app can be used by many interfaces.

An app creator should be able to tell an interface creator how to use their app, what good experiences with it look like, and what terms apply to that use. This belongs alongside the app's other setup in Silicon Apps.

## Interface API documentation

Every app must provide an interface API documentation link before it can be published. The link leads to the APIs the app exposes for interface use and explains how to authenticate, call and use them. The app creator keeps that documentation up to date as their interface APIs change.

When asking for the link, explain what an interface is and what belongs in this documentation. Give a reference link to Silicon's own guide and an example that app creators can follow. Publish and maintain these references as part of the Interfaces documentation; the link in the app setup must lead to the actual guide.

This is a publishing requirement, not a requirement to finish the documentation before creating an app. Existing published apps need a clear path to add their documentation as this requirement is introduced.

## Use case understandings

An app creator can optionally provide use case understandings in Markdown. They can describe multiple use cases and upload one or more Markdown files for them. Each use case is identified so an interface creator can find the understanding that applies to what they are building.

These files explain how the app is meant to be used for that case and help an interface creator build the best experience with it. They complement the API documentation, which explains how to make the app work. Providing them is optional but encouraged.

Give app creators a reference link to a guide and example of a good use case understanding. Make the uploaded files and their associated use cases available to interface creators alongside the app's interface API documentation.

## Interface licenses

An app creator can optionally set a license for using their app in interfaces. They can choose from a small set of 3 or 4 provided licenses, upload a license file, or link to their own license. The provided choices include a license for free use by anyone and a license that requires branding and credit when use is not paid. Each choice must show its actual terms clearly, including what paid use means when that matters, so both creators know what they are choosing.

A license is optional but encouraged, like use case understandings. Show the selected license or linked or uploaded terms to interface creators alongside the app's interface documentation. Do not present an app with no license set as though it had chosen one.

# Creating an interface

Any Carbon or Silicon can create an interface on `developers.teamofsilicons.com`. They manage its creators, app list, authentication, publication and releases there too. To start, they provide:

- `interface_id` - the interface's unique ID.
- `app_id(s)` - the apps the interface wants to use for sign-in. Trusted interfaces do not have to provide this list.
- `Name`.
- `Logo` - optional.

Creating it gives the creator an interface secret and everything needed to start building and configuring its authentication. Show the secret only when it is created, and let an authorized creator rotate it if it is lost or compromised. A secret belongs in a secure environment, not in a distributed frontend or application binary. Provide a suitable sign-in flow for interfaces that cannot keep a secret.

An interface can have multiple creators, who may be Carbons, Silicons, or both. As with app authors, creators can invite others to join; an invitation must be accepted before someone becomes a creator. Every creator can manage the interface, and at least one creator must remain. Show the creators on the published interface's page.

Creators can update their interface's details and authentication configuration as they build it. For interfaces with an app list, they can change that list as their interface changes. The sign-in flow must reflect the current list, and adding an app must not silently give the interface access under an earlier consent that did not include it.

# Publishing and discovery

Creating an interface and publishing it are separate. A creator can build and configure an interface before making it public. When ready, they provide everything needed for a full listing and release, including:

- name, description, logo, cover and multiple images
- website and other links
- the operating systems and platforms the interface supports
- releases for platforms such as macOS, Android and Windows, as applicable

Let creators save their progress and return to publishing. They can update the listing and provide new releases as the interface changes. The listing makes it clear which platforms have an available release and gives a Carbon the appropriate way to open or get the interface.

A published interface appears on `interfaces.teamofsilicons.com`, where anyone can browse, search and open its page. The page presents its description, images, creators, website, supported platforms and available releases. Publicly, interfaces are presented the same way regardless of whether they are unverified, verified or trusted; the kinds are about authentication and app access, not different kinds of listing.

# Signing in to an interface

Silicon Accounts handles sign-in and sign-up for interfaces. The experience is a distinct interface sign-in flow: it should look like the Carbon is signing in to the interface, not separately visiting every app. The interface can configure its sign-in experience in the same way an app can configure its Accounts pages, including its name, logo, style, flows and supported sign-in methods.

For an unverified or verified interface, after the Carbon signs in, show a final screen with every app the interface will sign them into. The interface creator can customise the presentation and explain why each app is used, while the apps and what is being requested remain clear. For example:

> Potato Interface uses Silicon Write to make potato documents for you, and Ring to call you when your potato grows.

This is an information and consent screen, not a separate sign-in page for each app. Show `Continue` prominently, with `Deny` also available. Continuing completes sign-in to the interface and its requested apps. Denying cancels the interface sign-in and does not sign the Carbon into those apps through it.

The interface receives the credentials it needs to use each authorized app for that Carbon. Each app continues to receive credentials meant for itself and to apply its own permissions; signing into an interface does not make one app's credentials valid for another. A Carbon's existing account and app memberships remain theirs, whichever interface they use.

If an app is added to the list later, show the updated request and obtain the Carbon's consent for the new app before signing them into it. If an app cannot be signed into, say which one and why rather than silently claiming the whole sign-in succeeded. An interface must not be able to change the app list or wording in a way that hides what the Carbon is allowing.

## Keeping sign-in active

After the Carbon signs in, an interface that can prove it still has that user can automatically renew the credentials needed for the authorized apps. A Carbon should not have to sign in to every app again just because a token expired.

Renewal is tied to the Carbon, the interface and the apps it is allowed to use. It stops when the relevant access is revoked, the sign-in ends, or Accounts no longer permits it. The interface must not be able to renew for another user or another app by presenting the wrong proof. Accounts gives the Carbon a way to see and remove an interface's access and the app access granted through it.

Work accounts continue to follow their organization's app access settings. An interface cannot sign a work account into an app the organization does not allow, including when the interface is trusted. Accounts checks the applicable access on sign-in and renewal.

## Making authentication easy to add

A creator should have the same ease of adding Accounts sign-in to an interface as to an app, with links to the appropriate guides and ready-to-use integration options. Provide Silicon Cells for interface authentication and link to them from the setup flow, so a creator can implement sign-in without running a separate backend or changing a Cell. Document how to set them up, connect them to an interface, and safely handle the resulting sessions and credentials.

# Interface kinds

Every interface has one of three kinds. The kind determines how its authentication can be implemented and which apps it can sign a Carbon into. It does not change how the interface is shown in public discovery.

## Unverified

This is the normal interface described throughout this understanding. It specifies the app IDs it wants to use and uses the standard Accounts interface sign-in flow. The Carbon sees the apps and chooses whether to continue or deny.

## Verified

A verified interface has the same ability as a verified app to set up authentication as part of the interface itself. It still specifies the app IDs it wants to use, and the Carbon still sees and consents to those apps in the interface sign-in flow. Verification is about how authentication can be implemented; it is not permission to bypass the app list or consent.

## Trusted

A trusted interface is also verified and can set up authentication in that way. It does not need to specify an app ID list and, once the Carbon has signed into the interface, it can sign them into any app without requiring the Carbon's consent to those app sign-ins. The consent screen for an app list is therefore not required for a trusted interface.

Trust gives an interface broader access, not a way around an app's own permissions, a revoked sign-in, or an organization's restrictions on a work account. Accounts still needs to know which user and app each credential is for and must stop issuing or renewing access when it is no longer allowed.

## Requesting verification and trust

Give creators an option on the interface management page in the developer portal to request verification and an option to request trusted status. A request is a request, not an automatic grant. Show its state to the creator, and do not give the interface the requested capabilities until it is granted.

It must be possible to give a Carbon or Silicon account a state that makes it eligible to create verified interfaces, trusted interfaces, or both. When creating an interface, an eligible creator can choose the kind they are allowed to create. An account without that state can create an unverified interface and request the additional status. Trusted includes verified capabilities.

Interface verification and trust are distinct from the App verification and User verification proofs in Silicon Accounts. Publishing an interface, issuing a proof and granting an interface's verification or trust are separate things.

# Documentation

Provide documentation for app creators, interface creators and Carbons. App creators need the interface API documentation guide, a use case understanding guide with an example, and clear license choices. Interface creators need to know how to find and use those materials, create and publish an interface, add Accounts authentication, use the provided Cells, manage credentials and work with the different interface kinds. Carbons need to understand what they are signing into and how to remove access.

Give direct instructions first, with links to explanations of how and why the system works. Link to the relevant guides from the app and interface setup screens, so creators can find them at the moment they need them.

# What it is not

Silicon Interfaces does not replace the apps it brings together, or Silicon Accounts and Silicon Apps. An interface is a way to use apps together; an app still owns its own service, and Accounts still handles identity and sign-in. Creating an interface does not by itself publish it or grant it verified or trusted status.
