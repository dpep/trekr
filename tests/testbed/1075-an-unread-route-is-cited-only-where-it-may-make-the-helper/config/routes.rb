Rails.application.routes.draw do
  get "home", to: "home#index", as: :home
  mount Blog::Engine => "/blog"
  mount Shop::Engine => "/shop"
  resources Rails.configuration.x.resource
end
