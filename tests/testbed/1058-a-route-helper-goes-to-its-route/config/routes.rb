Rails.application.routes.draw do
  resources :posts, only: [:index, :show] do
    resources :comments, only: :create
  end
  get "old", to: redirect("/new")
  mount Billing::Engine => "/billing"
  draw :admin
end
