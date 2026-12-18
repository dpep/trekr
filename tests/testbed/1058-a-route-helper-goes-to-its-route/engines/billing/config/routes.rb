Billing::Engine.routes.draw do
  resources :invoices, only: :index
  resources :posts, only: :index
end
