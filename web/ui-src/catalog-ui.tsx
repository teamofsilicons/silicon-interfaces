// Server-render the same Silicon UI components used by the Developer portal.
// The catalog uses native form navigation, so no client runtime is required.
import React from 'react';
import {renderToStaticMarkup} from 'react-dom/server';
import {Button} from './silicon-ui/button/button';
import {Input} from './silicon-ui/input/input';
import {Badge} from './silicon-ui/badge/badge';
import {EmptyState} from './silicon-ui/empty-state/empty-state';
import {Card} from './silicon-ui/card/card';
import buttonStyles from './silicon-ui/button/button.module.css';
import './silicon-ui/foundation.css';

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
  return renderToStaticMarkup(<EmptyState title={title} description={description} action={href && action ? <a className={linkClasses('secondary')} href={href}>{action}</a> : undefined}/>);
}
// Silicon UI's Button renders a button; navigation stays a genuine anchor.
export function linkClasses(variant: 'primary' | 'secondary' = 'primary') {
  return [buttonStyles.button, buttonStyles[variant], buttonStyles.md, 'ui-link'].join(' ');
}
