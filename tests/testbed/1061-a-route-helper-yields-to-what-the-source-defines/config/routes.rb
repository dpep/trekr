Rails.application.routes.draw do
  resources :invoices
  get 'login', to: 'sessions#new'
  get 'home', to: 'home#show'
  get 'inbox', to: 'inboxes#show'
  mount Billing::Engine => '/shop', as: 'store'
end
