// Server-render Silicon UI components for the pages that server.mjs builds.
// The catalog uses native form navigation, so no client runtime is required.
import React from 'react';
import {renderToStaticMarkup} from 'react-dom/server';
import {Button} from '@teamofsilicons/silicon-ui/button';
import {ButtonLink} from '@teamofsilicons/silicon-ui/button-link';
import {Input} from '@teamofsilicons/silicon-ui/input';
import {Badge} from '@teamofsilicons/silicon-ui/badge';
import {EmptyState} from '@teamofsilicons/silicon-ui/empty-state';
import {Card} from '@teamofsilicons/silicon-ui/card';
import '@teamofsilicons/silicon-ui/styles.css';

interface Link {
  href: string;
  text: string;
  variant?: 'primary' | 'secondary';
  className?: string;
  newTab?: boolean;
}
function LinkButton({href, text, variant = 'primary', className, newTab}: Link) {
  return <ButtonLink href={href} variant={variant} className={['ui-link', className].filter(Boolean).join(' ')} {...(newTab ? {target:'_blank',rel:'noopener noreferrer'} : {})}>{text}</ButtonLink>;
}
/** A link that looks like a button. React escapes the text and the address; pass an address from a listing through safeUrl() first. */
export function buttonLink(link: Link) {
  return renderToStaticMarkup(<LinkButton {...link}/>);
}

export function searchControls(query: string) {
  return renderToStaticMarkup(<><Input label="Search interfaces" id="q" type="search" name="q" defaultValue={query} placeholder="Search by name or description" maxLength={120}/><Button type="submit" variant="primary">Search</Button></>);
}
export function badge(text: string) {
  return renderToStaticMarkup(<Badge tone="neutral" size="sm">{text}</Badge>);
}
export function catalogCard(item: {href: string; id: string; title: string; description: string; byline: string; logoUrl: string; platforms: string[]}) {
  const avatar = item.logoUrl ? <img src={item.logoUrl} alt="" loading="lazy"/> : <span className="card-initial">{item.title.slice(0,1).toUpperCase()}</span>;
  return renderToStaticMarkup(<a className="catalog-card" href={item.href} aria-label={`${item.title}, ${item.id}`}><Card title={item.title} description={item.description} avatar={avatar} meta={item.byline}>
    {item.platforms.length ? <div className="platforms">{item.platforms.map((platform, index) => <Badge key={index} tone="neutral" size="sm">{platform}</Badge>)}</div> : null}
  </Card></a>);
}
export function emptyState(title: string, description: string, href?: string, action?: string) {
  return renderToStaticMarkup(<EmptyState title={title} description={description} action={href && action ? <LinkButton variant="secondary" href={href} text={action}/> : undefined}/>);
}
