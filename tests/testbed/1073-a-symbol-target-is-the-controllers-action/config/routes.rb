Rails.application.routes.draw do
  controller :sessions do
    get "signin" => :new
    delete "signout", to: :destroy
  end
end
