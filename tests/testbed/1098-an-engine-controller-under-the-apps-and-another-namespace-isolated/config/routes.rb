Rails.application.routes.draw do
  get "home", to: "home#index", as: :home
  mount Blog::Engine => "/blog", as: "blog_engine"
  mount Shop::Engine => "/shop"
end
